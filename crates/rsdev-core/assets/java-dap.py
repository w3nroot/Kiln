# Un adaptateur DAP minimal pour Java, sans dépendance : il compile avec `javac -g`, lance la JVM avec l'agent
# JDWP et traduit le protocole de débogage de la JVM (JDWP) en Debug Adapter Protocol, sur stdin/stdout.
import json
import os
import queue
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading

PROTO = os.fdopen(os.dup(1), "wb", buffering=0)
PLOCK = threading.Lock()
SEQ = [0]
EVENTS = queue.Queue()  # requêtes DAP et événements JDWP, traités par la boucle principale


def send(message):
    with PLOCK:
        SEQ[0] += 1
        message["seq"] = SEQ[0]
        data = json.dumps(message).encode()
        PROTO.write(b"Content-Length: %d\r\n\r\n" % len(data) + data)


def respond(request, body=None, error=None):
    message = {"type": "response", "request_seq": request["seq"], "command": request["command"], "success": error is None}
    if error is None:
        message["body"] = body or {}
    else:
        message["message"] = error
        message["body"] = {"error": {"format": error}}
    send(message)


def emit(event, body=None):
    send({"type": "event", "event": event, "body": body or {}})


def dap_reader():
    stdin = sys.stdin.buffer
    while True:
        length = None
        while True:
            line = stdin.readline()
            if not line:
                os._exit(0)
            line = line.strip()
            if not line:
                break
            if line.lower().startswith(b"content-length:"):
                length = int(line.split(b":")[1])
        if length is not None:
            EVENTS.put(("dap", json.loads(stdin.read(length))))


# — JDWP —
class Data:
    def __init__(self, raw, sizes):
        self.raw, self.at, self.sizes = raw, 0, sizes

    def take(self, n):
        chunk = self.raw[self.at : self.at + n]
        self.at += n
        return chunk

    def u8(self):
        return self.take(1)[0]

    def i32(self):
        return struct.unpack(">i", self.take(4))[0]

    def i64(self):
        return struct.unpack(">q", self.take(8))[0]

    def ident(self, kind):
        return int.from_bytes(self.take(self.sizes[kind]), "big")

    def string(self):
        return self.take(self.i32()).decode("utf-8", "replace")

    def location(self):
        return (self.u8(), self.ident("reftype"), self.ident("method"), self.i64())


class Jdwp:
    def __init__(self, port):
        self.sock = socket.create_connection(("127.0.0.1", port), timeout=10)
        self.sock.sendall(b"JDWP-Handshake")
        if self.sock.recv(14) != b"JDWP-Handshake":
            raise RuntimeError("poignée de main JDWP refusée")
        self.sock.settimeout(None)
        self.next_id = 0
        self.wait = {}
        self.lock = threading.Lock()
        self.sizes = {"field": 8, "method": 8, "object": 8, "reftype": 8, "frame": 8}
        threading.Thread(target=self.read_loop, daemon=True).start()
        sizes = self.call(1, 7)
        for kind in ("field", "method", "object", "reftype", "frame"):
            self.sizes[kind] = sizes.i32()

    def recv_all(self, n):
        out = b""
        while len(out) < n:
            chunk = self.sock.recv(n - len(out))
            if not chunk:
                raise EOFError
            out += chunk
        return out

    def read_loop(self):
        try:
            while True:
                header = self.recv_all(11)
                length, ident, flags = struct.unpack(">iiB", header[:9])
                body = self.recv_all(length - 11)
                if flags & 0x80:
                    error = struct.unpack(">H", header[9:11])[0]
                    waiter = self.wait.pop(ident, None)
                    if waiter:
                        waiter.put((error, body))
                elif header[9] == 64 and header[10] == 100:
                    EVENTS.put(("jdwp", body))
        except (EOFError, OSError):
            EVENTS.put(("closed", None))

    def call(self, cmdset, cmd, payload=b""):
        with self.lock:
            self.next_id += 1
            ident = self.next_id
            waiter = queue.Queue()
            self.wait[ident] = waiter
            self.sock.sendall(struct.pack(">iiBBB", 11 + len(payload), ident, 0, cmdset, cmd) + payload)
        error, body = waiter.get(timeout=20)
        if error:
            raise RuntimeError(f"JDWP {cmdset}/{cmd} : erreur {error}")
        return Data(body, self.sizes)

    def ident(self, value, kind):
        return value.to_bytes(self.sizes[kind], "big")

    @staticmethod
    def string(text):
        data = text.encode()
        return struct.pack(">i", len(data)) + data


# — Le débogueur —
PRIMITIVE = {"B": 1, "C": 2, "F": 4, "D": 8, "I": 4, "J": 8, "S": 2, "Z": 1}
SKIP_DIRS = {".git", "target", "build", "node_modules", ".idea", ".gradle", ".settings", "out"}


class Debugger:
    def __init__(self):
        self.vm = None
        self.process = None
        self.workdir = None
        self.root = None
        self.sources = {}  # "pkg/Name" -> chemin
        self.desired = {}  # chemin -> [lignes]
        self.requests = {}  # chemin -> [identifiants de points d'arrêt]
        self.prepare = set()  # motifs de classes déjà surveillés
        self.thread = None
        self.frames = []
        self.refs = {}
        self.next_ref = 1
        self.step_request = None
        self.cache = {}
        self.exited = False

    # sources
    def scan(self, root):
        for base, dirs, files in os.walk(root):
            dirs[:] = [d for d in dirs if d not in SKIP_DIRS and not d.startswith(".")]
            for name in files:
                if name.endswith(".java"):
                    path = os.path.join(base, name)
                    try:
                        text = open(path, encoding="utf-8", errors="replace").read()
                    except OSError:
                        continue
                    package = re.search(r"^\s*package\s+([\w.]+)\s*;", text, re.M)
                    key = (package.group(1).replace(".", "/") + "/" if package else "") + name[:-5]
                    self.sources[key] = path

    def key_of(self, path):
        for key, known in self.sources.items():
            if known == path:
                return key
        return None

    def launch(self, request):
        arguments = request["arguments"]
        program, cwd = arguments["program"], arguments.get("cwd") or os.getcwd()
        self.root = cwd
        self.scan(cwd)
        key = self.key_of(program) or os.path.basename(program)[:-5]
        main_class = key.replace("/", ".")
        self.workdir = tempfile.mkdtemp(prefix="kiln-java-")
        roots = [cwd, os.path.join(cwd, "src"), os.path.join(cwd, "src/main/java")]
        build = subprocess.run(
            ["javac", "-g", "-d", self.workdir, "-sourcepath", os.pathsep.join(roots), program],
            capture_output=True, text=True, cwd=cwd,
        )
        if build.returncode != 0:
            respond(request, error="Compilation :\n" + (build.stderr or build.stdout))
            return False
        self.process = subprocess.Popen(
            ["java", "-agentlib:jdwp=transport=dt_socket,server=y,suspend=y,address=127.0.0.1:0",
             "-cp", self.workdir, main_class],
            cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1,
        )
        port = None
        banner = queue.Queue()

        def pump(stream, category):
            for line in stream:
                if port is None and category == "stdout" and "Listening for transport" in line:
                    banner.put(int(line.strip().rsplit(" ", 1)[1]))
                elif "Listening for transport" in line or "Debugger" in line and "attached" in line:
                    continue
                else:
                    emit("output", {"category": category, "output": line})
            if category == "stdout":
                EVENTS.put(("closed", None))

        self.pumps = [
            threading.Thread(target=pump, args=(self.process.stdout, "stdout"), daemon=True),
            threading.Thread(target=pump, args=(self.process.stderr, "stderr"), daemon=True),
        ]
        for thread in self.pumps:
            thread.start()
        try:
            port = banner.get(timeout=15)
            self.vm = Jdwp(port)
        except Exception as error:
            respond(request, error=f"JVM injoignable : {error}")
            return False
        respond(request)
        emit("initialized")
        return True

    # classes, méthodes, lignes
    def signature(self, ref):
        if ("sig", ref) not in self.cache:
            data = self.vm.call(2, 1, self.vm.ident(ref, "reftype"))
            self.cache[("sig", ref)] = data.string()
        return self.cache[("sig", ref)]

    def methods(self, ref):
        if ("methods", ref) not in self.cache:
            data = self.vm.call(2, 5, self.vm.ident(ref, "reftype"))
            found = {}
            for _ in range(data.i32()):
                ident = data.ident("method")
                name, sig, mods = data.string(), data.string(), data.i32()
                found[ident] = (name, sig, mods)
            self.cache[("methods", ref)] = found
        return self.cache[("methods", ref)]

    def line_table(self, ref, method):
        if ("lines", ref, method) not in self.cache:
            data = self.vm.call(6, 1, self.vm.ident(ref, "reftype") + self.vm.ident(method, "method"))
            data.i64(), data.i64()
            self.cache[("lines", ref, method)] = [(data.i64(), data.i32()) for _ in range(data.i32())]
        return self.cache[("lines", ref, method)]

    def variable_table(self, ref, method):
        if ("vars", ref, method) not in self.cache:
            data = self.vm.call(6, 2, self.vm.ident(ref, "reftype") + self.vm.ident(method, "method"))
            data.i32()
            found = []
            for _ in range(data.i32()):
                start = data.i64()
                name, sig, length, slot = data.string(), data.string(), data.i32(), data.i32()
                found.append((start, name, sig, length, slot))
            self.cache[("vars", ref, method)] = found
        return self.cache[("vars", ref, method)]

    def line_at(self, ref, method, index):
        best = None
        for code, line in self.line_table(ref, method):
            if code <= index and (best is None or code >= best[0]):
                best = (code, line)
        return best[1] if best else 0

    def loaded_classes(self, key):
        """Les classes chargées d'un fichier source : la classe elle-même et ses classes imbriquées."""
        data = self.vm.call(1, 3)
        found = []
        for _ in range(data.i32()):
            tag, ref, sig, _status = data.u8(), data.ident("reftype"), data.string(), data.i32()
            if tag == 1 and (sig == f"L{key};" or sig.startswith(f"L{key}$")):
                found.append(ref)
        return found

    # points d'arrêt
    def set_breakpoints(self, request):
        path = request["arguments"]["source"]["path"]
        for ident in self.requests.pop(path, []):
            try:
                self.vm.call(15, 2, bytes([2]) + struct.pack(">i", ident))
            except Exception:
                pass
        lines = [b["line"] for b in request["arguments"].get("breakpoints", [])]
        self.desired[path] = lines
        key = self.key_of(path)
        verified = []
        if key and self.vm:
            self.watch(key)
            ids = []
            for ref in self.loaded_classes(key):
                ids += self.place(ref, lines)
            self.requests[path] = ids
        for line in lines:
            verified.append({"verified": True, "line": line})
        respond(request, {"breakpoints": verified})

    def watch(self, key):
        pattern = key.replace("/", ".") + "*"
        if pattern in self.prepare:
            return
        self.prepare.add(pattern)
        payload = bytes([8, 2]) + struct.pack(">i", 1) + bytes([5]) + self.vm.string(pattern)
        self.vm.call(15, 1, payload)

    def place(self, ref, lines):
        """Pose un point d'arrêt par ligne voulue dans cette classe ; rend les identifiants des demandes."""
        ids = []
        table = []
        for method in self.methods(ref):
            for code, line in self.line_table(ref, method):
                table.append((line, code, method))
        for wanted in lines:
            above = [entry for entry in table if entry[0] >= wanted]
            if not above:
                continue
            line = min(entry[0] for entry in above)
            _, code, method = min((e for e in above if e[0] == line), key=lambda e: e[1])
            location = bytes([1]) + self.vm.ident(ref, "reftype") + self.vm.ident(method, "method") + struct.pack(">q", code)
            payload = bytes([2, 2]) + struct.pack(">i", 1) + bytes([7]) + location
            ids.append(self.vm.call(15, 1, payload).i32())
        return ids

    # arrêts
    def on_jdwp(self, body):
        data = Data(body, self.vm.sizes)
        policy, count = data.u8(), data.i32()
        stop = None
        for _ in range(count):
            kind, request_id = data.u8(), data.i32()
            if kind in (1, 2):
                thread, location = data.ident("object"), data.location()
                stop = (thread, location, "breakpoint" if kind == 2 else "step")
                if kind == 1 and request_id == self.step_request:
                    self.clear_step()
            elif kind == 8:
                data.ident("object")
                data.u8()
                ref, sig, _ = data.ident("reftype"), data.string(), data.i32()
                self.cache.pop(("sig", ref), None)
                key = sig[1:-1].split("$")[0]
                path = self.sources.get(key)
                if path and self.desired.get(path):
                    self.requests.setdefault(path, []).extend(self.place(ref, self.desired[path]))
            elif kind == 90:
                # Le démarrage de la JVM : elle reste suspendue jusqu'à `configurationDone`.
                data.ident("object")
                policy = 0
            elif kind == 99:
                self.finish(0)
                return
        if stop:
            self.thread = stop[0]
            self.build_frames()
            emit("stopped", {"reason": stop[2], "threadId": 1, "allThreadsStopped": True})
        elif policy != 0:
            self.vm.call(1, 9)

    def clear_step(self):
        if self.step_request is not None:
            try:
                self.vm.call(15, 2, bytes([1]) + struct.pack(">i", self.step_request))
            except Exception:
                pass
            self.step_request = None

    def build_frames(self):
        self.refs, self.next_ref = {}, 1
        data = self.vm.call(11, 6, self.vm.ident(self.thread, "object") + struct.pack(">ii", 0, -1))
        self.frames = []
        for _ in range(data.i32()):
            frame = data.ident("frame")
            _tag, ref, method, index = data.location()
            self.frames.append((frame, ref, method, index))

    def path_of(self, ref):
        key = self.signature(ref)[1:-1].split("$")[0]
        return self.sources.get(key)

    # valeurs
    def read_value(self, data, tag):
        char = chr(tag)
        if char in PRIMITIVE:
            raw = data.take(PRIMITIVE[char])
            fmt = {"B": ">b", "C": ">H", "F": ">f", "D": ">d", "I": ">i", "J": ">q", "S": ">h", "Z": ">b"}[char]
            value = struct.unpack(fmt, raw)[0]
            if char == "C":
                return chr(value)
            if char == "Z":
                return bool(value)
            return value
        if char == "V":
            return None
        return data.ident("object")

    def tagged(self, data):
        tag = data.u8()
        return tag, self.read_value(data, tag)

    def show(self, tag, value):
        char = chr(tag)
        if char == "Z":
            return "true" if value else "false"
        if char == "C":
            return repr(value)
        if char in PRIMITIVE:
            return str(value)
        if not value:
            return "null", 0
        if char == "s":
            text = self.vm.call(10, 1, self.vm.ident(value, "object")).string()
            return json.dumps(text[:200], ensure_ascii=False), 0
        kind = self.vm.call(9, 1, self.vm.ident(value, "object"))
        kind.u8()
        sig = self.signature(kind.ident("reftype"))
        if char == "[":
            size = self.vm.call(13, 1, self.vm.ident(value, "object")).i32()
            return f"{self.pretty(sig[1:])}[{size}]", self.keep(("array", value))
        return f"{self.pretty(sig)}@{value}", self.keep(("object", value))

    def pretty(self, sig):
        names = {"I": "int", "J": "long", "D": "double", "F": "float", "Z": "boolean", "B": "byte", "C": "char", "S": "short"}
        if sig in names:
            return names[sig]
        if sig.startswith("["):
            return self.pretty(sig[1:]) + "[]"
        return sig[1:-1].replace("/", ".") if sig.startswith("L") else sig

    def keep(self, target):
        self.refs[self.next_ref] = target
        self.next_ref += 1
        return self.next_ref - 1

    def variable(self, name, tag, value):
        shown = self.show(tag, value)
        if isinstance(shown, tuple):
            return {"name": name, "value": shown[0], "variablesReference": shown[1]}
        return {"name": name, "value": shown, "variablesReference": 0}

    def locals_of(self, frame_ix):
        frame, ref, method, index = self.frames[frame_ix]
        names = self.methods(ref)[method]
        result = []
        slots = [(n, s, sl) for start, n, s, length, sl in self.variable_table(ref, method) if start <= index < start + length]
        thread = self.vm.ident(self.thread, "object")
        if not names[2] & 8:
            this = self.vm.call(16, 3, thread + self.vm.ident(frame, "frame"))
            tag = this.u8()
            value = this.ident("object")
            if value:
                result.append(self.variable("this", tag, value))
        if slots:
            payload = thread + self.vm.ident(frame, "frame") + struct.pack(">i", len(slots))
            for _, sig, slot in slots:
                payload += struct.pack(">i", slot) + bytes([ord(sig[0]) if sig[0] not in "L[" else 76])
            data = self.vm.call(16, 1, payload)
            for (name, _, _), _ in zip(slots, range(data.i32())):
                tag, value = self.tagged(data)
                result.append(self.variable(name, tag, value))
        return result

    def children(self, target):
        kind, ident = target
        result = []
        if kind == "array":
            length = self.vm.call(13, 1, self.vm.ident(ident, "object")).i32()
            data = self.vm.call(13, 2, self.vm.ident(ident, "object") + struct.pack(">ii", 0, min(length, 100)))
            tag, count = data.u8(), data.i32()
            for i in range(count):
                if chr(tag) in PRIMITIVE:
                    value, etag = self.read_value(data, tag), tag
                else:
                    etag, value = self.tagged(data)
                result.append(self.variable(f"[{i}]", etag, value))
            return result
        info = self.vm.call(9, 1, self.vm.ident(ident, "object"))
        info.u8()
        ref = info.ident("reftype")
        fields = self.vm.call(2, 4, self.vm.ident(ref, "reftype"))
        wanted = []
        for _ in range(fields.i32()):
            fid, name, _sig, mods = fields.ident("field"), fields.string(), fields.string(), fields.i32()
            if not mods & 8:
                wanted.append((fid, name))
        if wanted:
            payload = self.vm.ident(ident, "object") + struct.pack(">i", len(wanted))
            payload += b"".join(self.vm.ident(fid, "field") for fid, _ in wanted)
            data = self.vm.call(9, 2, payload)
            data.i32()
            for fid, name in wanted:
                tag, value = self.tagged(data)
                result.append(self.variable(name, tag, value))
        return result

    # requêtes DAP
    def answer(self, request):
        command, args = request["command"], request.get("arguments", {})
        try:
            if command == "threads":
                respond(request, {"threads": [{"id": 1, "name": "main"}]})
            elif command == "stackTrace":
                out = []
                for ix, (frame, ref, method, index) in enumerate(self.frames[: args.get("levels", 50)]):
                    path = self.path_of(ref)
                    name = self.methods(ref)[method][0]
                    simple = self.pretty(self.signature(ref)).rsplit(".", 1)[-1]
                    item = {"id": ix, "name": f"{simple}.{name}", "line": self.line_at(ref, method, index), "column": 1}
                    if path:
                        item["source"] = {"path": path, "name": os.path.basename(path)}
                    out.append(item)
                respond(request, {"stackFrames": out, "totalFrames": len(self.frames)})
            elif command == "scopes":
                ref = self.keep(("locals", args["frameId"]))
                respond(request, {"scopes": [{"name": "Locales", "variablesReference": ref, "expensive": False}]})
            elif command == "variables":
                target = self.refs.get(args["variablesReference"])
                if target is None:
                    respond(request, {"variables": []})
                elif target[0] == "locals":
                    respond(request, {"variables": self.locals_of(target[1])})
                else:
                    respond(request, {"variables": self.children(target)})
            elif command == "evaluate":
                name = args["expression"].strip()
                found = [v for v in self.locals_of(args.get("frameId", 0)) if v["name"] == name]
                if not found:
                    respond(request, error="Seul un nom de variable locale peut être évalué")
                else:
                    respond(request, {"result": found[0]["value"], "variablesReference": found[0]["variablesReference"]})
            elif command == "continue":
                respond(request, {"allThreadsContinued": True})
                self.vm.call(1, 9)
            elif command in ("next", "stepIn", "stepOut"):
                respond(request)
                depth = {"stepIn": 0, "next": 1, "stepOut": 2}[command]
                self.clear_step()
                # Pas de modificateur « count » : avec lui, la JVM ne signale jamais le pas.
                payload = bytes([1, 2]) + struct.pack(">i", 1)
                payload += bytes([10]) + self.vm.ident(self.thread, "object") + struct.pack(">ii", 1, depth)
                self.step_request = self.vm.call(15, 1, payload).i32()
                self.vm.call(1, 9)
            else:
                respond(request)
        except Exception as error:
            respond(request, error=f"{type(error).__name__}: {error}")

    def finish(self, code):
        if self.exited:
            return
        self.exited = True
        if self.process:
            try:
                code = self.process.wait(timeout=5)
            except Exception:
                self.process.kill()
            # La sortie finit de se lire avant d'annoncer la fin, sinon ses dernières lignes se perdent.
            for thread in getattr(self, "pumps", []):
                thread.join(timeout=2)
        emit("exited", {"exitCode": code})
        emit("terminated")
        if self.workdir:
            shutil.rmtree(self.workdir, ignore_errors=True)
        os._exit(0)


def main():
    threading.Thread(target=dap_reader, daemon=True).start()
    debugger = Debugger()
    while True:
        kind, item = EVENTS.get()
        if kind == "closed":
            debugger.finish(0)
        elif kind == "jdwp":
            try:
                debugger.on_jdwp(item)
            except Exception as error:
                emit("output", {"category": "stderr", "output": f"adaptateur : {error}\n"})
        else:
            command = item["command"]
            if command == "initialize":
                respond(item, {"supportsConfigurationDoneRequest": True})
            elif command == "launch":
                debugger.launch(item)
            elif command == "setBreakpoints":
                debugger.set_breakpoints(item)
            elif command == "configurationDone":
                respond(item)
                if debugger.vm:
                    debugger.vm.call(1, 9)
            elif command == "disconnect":
                respond(item)
                if debugger.process:
                    debugger.process.kill()
                if debugger.workdir:
                    shutil.rmtree(debugger.workdir, ignore_errors=True)
                os._exit(0)
            elif debugger.vm:
                debugger.answer(item)
            else:
                respond(item)


main()

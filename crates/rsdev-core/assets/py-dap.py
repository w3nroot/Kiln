# Un adaptateur DAP minimal pour Python, sans dépendance : il fait tourner le programme sous `bdb`
# (le module de la bibliothèque standard derrière pdb) et parle le Debug Adapter Protocol sur stdin/stdout.
import bdb
import json
import os
import queue
import sys
import threading

# Le protocole garde la vraie sortie standard ; celle du programme passe par des événements `output`.
PROTO = os.fdopen(os.dup(1), "wb", buffering=0)
LOCK = threading.Lock()
SEQ = [0]
ME = os.path.abspath(__file__)


def send(message):
    with LOCK:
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


class Out:
    def __init__(self, category):
        self.category = category

    def write(self, text):
        if text:
            emit("output", {"category": self.category, "output": text})
        return len(text)

    def flush(self):
        pass

    def isatty(self):
        return False


requests = queue.Queue()


def reader():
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
        if length is None:
            continue
        request = json.loads(stdin.read(length))
        if request["command"] == "setBreakpoints":
            debugger.set_breakpoints(request)
        elif request["command"] == "disconnect":
            respond(request)
            os._exit(0)
        else:
            requests.put(request)


def show(value):
    try:
        text = repr(value)
    except Exception as error:  # un __repr__ qui échoue ne doit pas arrêter le débogueur
        text = f"<{type(error).__name__} dans repr>"
    return text if len(text) <= 200 else text[:200] + "…"


class Debugger(bdb.Bdb):
    def __init__(self):
        super().__init__()
        self.first = True
        self.refs = {}
        self.next_ref = 1
        self.frames = []
        self.file_breaks = {}

    def reference(self, value):
        expandable = isinstance(value, (dict, list, tuple, set, frozenset)) or (
            hasattr(value, "__dict__") and not isinstance(value, type) and not callable(value)
        )
        if not expandable:
            return 0
        self.refs[self.next_ref] = value
        self.next_ref += 1
        return self.next_ref - 1

    def set_breakpoints(self, request):
        path = request["arguments"]["source"]["path"]
        for line in self.file_breaks.get(path, []):
            self.clear_break(path, line)
        found, lines = [], []
        for wish in request["arguments"].get("breakpoints", []):
            line = wish["line"]
            error = self.set_break(path, line, cond=wish.get("condition"))
            found.append({"verified": error is None, "line": line})
            if error is None:
                lines.append(line)
        self.file_breaks[path] = lines
        respond(request, {"breakpoints": found})

    # — arrêts —
    def user_line(self, frame):
        if self.first:
            self.first = False
            if not self.break_here(frame):
                self.set_continue()
                return
        self.interact(frame, "breakpoint" if frame.f_lineno in self.get_file_breaks(self.canonic(frame.f_code.co_filename)) else "step")

    def user_return(self, frame, value):
        pass

    def user_exception(self, frame, info):
        pass

    def interact(self, frame, reason):
        self.refs = {}
        self.next_ref = 1
        stack = []
        while frame is not None:
            name = os.path.abspath(frame.f_code.co_filename)
            if name != ME and not name.startswith("<") and "/bdb.py" not in name:
                stack.append(frame)
            frame = frame.f_back
        self.frames = stack
        emit("stopped", {"reason": reason, "threadId": 1, "allThreadsStopped": True})
        while True:
            request = requests.get()
            if self.answer(request):
                return

    def answer(self, request):
        """Vrai quand le programme doit reprendre."""
        command, args = request["command"], request.get("arguments", {})
        try:
            if command == "threads":
                respond(request, {"threads": [{"id": 1, "name": "main"}]})
            elif command == "stackTrace":
                frames = []
                for ix, frame in enumerate(self.frames[: args.get("levels", 50)]):
                    path = os.path.abspath(frame.f_code.co_filename)
                    frames.append({"id": ix, "name": frame.f_code.co_name, "line": frame.f_lineno, "column": 1,
                                   "source": {"path": path, "name": os.path.basename(path)}})
                respond(request, {"stackFrames": frames, "totalFrames": len(self.frames)})
            elif command == "scopes":
                frame = self.frames[args["frameId"]]
                self.refs[self.next_ref] = ("locals", frame)
                self.next_ref += 1
                respond(request, {"scopes": [{"name": "Locales", "variablesReference": self.next_ref - 1, "expensive": False}]})
            elif command == "variables":
                respond(request, {"variables": self.variables(self.refs.get(args["variablesReference"]))})
            elif command == "evaluate":
                frame = self.frames[args.get("frameId", 0)]
                value = eval(args["expression"], frame.f_globals, frame.f_locals)
                respond(request, {"result": show(value), "variablesReference": self.reference(value)})
            elif command == "continue":
                respond(request, {"allThreadsContinued": True})
                self.set_continue()
                return True
            elif command == "next":
                respond(request)
                self.set_next(self.frames[0])
                return True
            elif command == "stepIn":
                respond(request)
                self.set_step()
                return True
            elif command == "stepOut":
                respond(request)
                self.set_return(self.frames[0])
                return True
            else:
                respond(request)
        except Exception as error:
            respond(request, error=f"{type(error).__name__}: {error}")
        return False

    def variables(self, target):
        if target is None:
            return []
        if isinstance(target, tuple) and target and target[0] == "locals":
            items = [(k, v) for k, v in target[1].f_locals.items() if not k.startswith("__")]
        elif isinstance(target, dict):
            items = [(show(k), v) for k, v in list(target.items())[:200]]
        elif isinstance(target, (list, tuple)):
            items = [(str(i), v) for i, v in enumerate(list(target)[:200])]
        elif isinstance(target, (set, frozenset)):
            items = [(str(i), v) for i, v in enumerate(list(target)[:200])]
        else:
            items = [(k, v) for k, v in vars(target).items() if not k.startswith("__")]
        return [{"name": str(name), "value": show(value), "variablesReference": self.reference(value)} for name, value in items]


debugger = Debugger()


def main():
    threading.Thread(target=reader, daemon=True).start()
    program, cwd = None, None
    while True:
        request = requests.get()
        command = request["command"]
        if command == "initialize":
            respond(request, {"supportsConfigurationDoneRequest": True, "supportsConditionalBreakpoints": True,
                              "supportsEvaluateForHovers": True})
        elif command == "launch":
            program = request["arguments"]["program"]
            cwd = request["arguments"].get("cwd")
            respond(request)
            emit("initialized")
        elif command == "configurationDone":
            respond(request)
            break
        elif command == "setExceptionBreakpoints":
            respond(request)
        else:
            respond(request)
    if cwd:
        os.chdir(cwd)
    sys.stdout, sys.stderr = Out("stdout"), Out("stderr")
    sys.argv = [program]
    sys.path.insert(0, os.path.dirname(program))
    with open(program, "rb") as source:
        code = compile(source.read(), program, "exec")
    scope = {"__name__": "__main__", "__file__": program, "__builtins__": __builtins__}
    code_value = 0
    try:
        debugger.run(code, scope)
    except SystemExit as stop:
        code_value = stop.code if isinstance(stop.code, int) else (0 if stop.code is None else 1)
    except BaseException:
        import traceback

        sys.stderr.write(traceback.format_exc())
        code_value = 1
    emit("exited", {"exitCode": code_value})
    emit("terminated")
    os._exit(0)


main()

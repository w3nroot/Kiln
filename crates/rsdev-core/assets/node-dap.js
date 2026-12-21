// Un adaptateur DAP minimal pour Node : il lance le programme avec `--inspect-brk` et traduit le protocole
// de l'inspecteur (CDP) en Debug Adapter Protocol, sur l'entrée et la sortie standard.
// Aucune dépendance : le client WebSocket est celui de Node (22 et plus).
'use strict';
const { spawn } = require('node:child_process');
const { pathToFileURL, fileURLToPath } = require('node:url');

let seq = 0;
let child = null;
let socket = null;
let cdpId = 0;
const cdpPending = new Map();
const scripts = new Map(); // scriptId -> url
const breakpoints = new Map(); // chemin -> [identifiants CDP]
const references = new Map(); // variablesReference -> objectId
let nextReference = 1;
let frames = [];
let started = false; // le premier arrêt (« break on start ») n'est pas montré
let configured = false;
let exited = false;

function send(message) {
  const text = JSON.stringify(message);
  process.stdout.write(`Content-Length: ${Buffer.byteLength(text)}\r\n\r\n${text}`);
}
function respond(request, body = {}, error = null) {
  send({
    seq: ++seq, type: 'response', request_seq: request.seq, command: request.command,
    success: error === null, ...(error === null ? { body } : { message: error, body: { error: { format: error } } }),
  });
}
function emit(event, body = {}) {
  send({ seq: ++seq, type: 'event', event, body });
}
function output(text, category = 'stdout') {
  if (text) emit('output', { category, output: text });
}

function cdp(method, params = {}) {
  return new Promise((resolve, reject) => {
    if (!socket || socket.readyState !== 1) return reject(new Error('inspecteur indisponible'));
    const id = ++cdpId;
    cdpPending.set(id, { resolve, reject });
    socket.send(JSON.stringify({ id, method, params }));
  });
}

function show(value) {
  if (!value) return 'undefined';
  switch (value.type) {
    case 'string': return JSON.stringify(value.value);
    case 'undefined': return 'undefined';
    case 'number': return value.unserializableValue ?? String(value.value);
    case 'boolean': return String(value.value);
    case 'bigint': return value.unserializableValue ?? String(value.value);
    default:
      if (value.subtype === 'null') return 'null';
      return (value.description ?? value.className ?? value.type).split('\n')[0];
  }
}
function reference(value) {
  if (value && value.objectId && value.type !== 'string') {
    const id = nextReference++;
    references.set(id, value.objectId);
    return id;
  }
  return 0;
}

function finish(code) {
  if (exited) return;
  exited = true;
  emit('exited', { exitCode: code ?? 0 });
  emit('terminated');
  setTimeout(() => process.exit(0), 50);
}

async function launch(request) {
  const { program, cwd, args = [] } = request.arguments;
  child = spawn(process.execPath, ['--inspect-brk=0', program, ...args], {
    cwd: cwd || process.cwd(), stdio: ['ignore', 'pipe', 'pipe'],
  });
  child.stdout.on('data', (data) => output(data.toString()));
  // « close » et non « exit » : il vient après la dernière lecture de la sortie, qui sinon se perd.
  child.on('close', (code) => finish(code));
  let banner = '';
  let connected = false;
  child.stderr.on('data', async (data) => {
    const text = data.toString();
    // À la fin du programme, Node attend que le débogueur se déconnecte avant de quitter.
    if (/Waiting for the debugger to disconnect/.test(text) && socket) socket.close();
    if (connected) return output(filterBanner(text), 'stderr');
    banner += text;
    const found = banner.match(/ws:\/\/[^\s]+/);
    if (!found) return;
    connected = true;
    output(filterBanner(banner), 'stderr');
    try {
      await attach(found[0]);
      respond(request);
      emit('initialized');
    } catch (error) {
      respond(request, {}, String(error.message ?? error));
    }
  });
}
function filterBanner(text) {
  return text
    .split('\n')
    .filter((l) => !/Debugger listening|For help, see|Debugger attached|Waiting for the debugger/.test(l))
    .join('\n');
}

function attach(url) {
  return new Promise((resolve, reject) => {
    socket = new WebSocket(url);
    socket.onerror = () => reject(new Error('connexion à l\'inspecteur impossible'));
    socket.onclose = () => finish(0);
    socket.onmessage = (message) => onCdp(JSON.parse(message.data));
    socket.onopen = async () => {
      try {
        await cdp('Runtime.enable');
        await cdp('Debugger.enable');
        resolve();
      } catch (error) { reject(error); }
    };
  });
}

function onCdp(message) {
  if (message.id) {
    const waiting = cdpPending.get(message.id);
    cdpPending.delete(message.id);
    if (!waiting) return;
    return message.error ? waiting.reject(new Error(message.error.message)) : waiting.resolve(message.result);
  }
  const { method, params } = message;
  if (method === 'Debugger.scriptParsed') scripts.set(params.scriptId, params.url);
  else if (method === 'Debugger.paused') paused(params);
  else if (method === 'Debugger.resumed') emit('continued', { threadId: 1, allThreadsContinued: true });
  // La console passe déjà par la sortie standard du programme : ne pas la montrer deux fois.
}

function paused(params) {
  frames = params.callFrames;
  references.clear();
  const byBreakpoint = (params.hitBreakpoints ?? []).length > 0;
  // Le premier arrêt est celui de `--inspect-brk` : on le saute, sauf si une ligne s'y trouve.
  if (!started && !byBreakpoint && params.reason !== 'exception') {
    started = true;
    return void cdp('Debugger.resume').catch(() => {});
  }
  started = true;
  const reason = byBreakpoint ? 'breakpoint' : params.reason === 'exception' ? 'exception' : 'step';
  emit('stopped', { reason, threadId: 1, allThreadsStopped: true });
}

function pathOf(url) {
  try { return url.startsWith('file:') ? fileURLToPath(url) : undefined; } catch { return undefined; }
}
function escapeRegex(text) { return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'); }

async function setBreakpoints(request) {
  const { source, breakpoints: wanted = [] } = request.arguments;
  const path = source.path;
  for (const id of breakpoints.get(path) ?? []) await cdp('Debugger.removeBreakpoint', { breakpointId: id }).catch(() => {});
  const ids = [];
  const verified = [];
  for (const wish of wanted) {
    try {
      const set = await cdp('Debugger.setBreakpointByUrl', {
        lineNumber: wish.line - 1,
        urlRegex: escapeRegex(pathToFileURL(path).href),
        ...(wish.condition ? { condition: wish.condition } : {}),
      });
      ids.push(set.breakpointId);
      verified.push({ verified: true, line: wish.line });
    } catch { verified.push({ verified: false, line: wish.line }); }
  }
  breakpoints.set(path, ids);
  respond(request, { breakpoints: verified });
}

function scopeName(type) {
  return { local: 'Locales', closure: 'Fermeture', block: 'Bloc', global: 'Globales', script: 'Script', with: 'With', catch: 'Catch', module: 'Module' }[type] ?? type;
}

async function handle(request) {
  const args = request.arguments ?? {};
  try {
    switch (request.command) {
      case 'initialize':
        return respond(request, { supportsConfigurationDoneRequest: true, supportsConditionalBreakpoints: true, supportsEvaluateForHovers: true });
      case 'launch': return await launch(request);
      case 'setBreakpoints': return await setBreakpoints(request);
      case 'setExceptionBreakpoints': return respond(request);
      case 'configurationDone':
        configured = true;
        respond(request);
        return void cdp('Runtime.runIfWaitingForDebugger').catch(() => {});
      case 'threads': return respond(request, { threads: [{ id: 1, name: 'main' }] });
      case 'stackTrace': {
        // Les fonctions internes de Node (`node:…`) ne disent rien du programme : on ne les montre pas.
        const list = frames
          .map((frame, id) => ({ frame, id, url: scripts.get(frame.location.scriptId) ?? '' }))
          .filter(({ url }) => !url.startsWith('node:'))
          .slice(0, args.levels ?? 50)
          .map(({ frame, id, url }) => {
            const path = pathOf(url);
            return {
              id, name: frame.functionName || '(anonyme)', line: frame.location.lineNumber + 1, column: (frame.location.columnNumber ?? 0) + 1,
              ...(path ? { source: { path, name: path.split('/').pop() } } : {}),
            };
          });
        return respond(request, { stackFrames: list, totalFrames: list.length });
      }
      case 'scopes': {
        const frame = frames[args.frameId];
        const scopes = (frame?.scopeChain ?? []).filter((s) => s.type !== 'global').map((scope) => ({
          name: scopeName(scope.type), variablesReference: reference(scope.object), expensive: false,
        }));
        return respond(request, { scopes });
      }
      case 'variables': {
        const objectId = references.get(args.variablesReference);
        if (!objectId) return respond(request, { variables: [] });
        const { result } = await cdp('Runtime.getProperties', { objectId, ownProperties: true, accessorPropertiesOnly: false });
        const variables = result
          .filter((p) => p.value || p.get)
          .map((p) => ({ name: p.name, value: p.value ? show(p.value) : '(accesseur)', variablesReference: reference(p.value) }));
        return respond(request, { variables });
      }
      case 'evaluate': {
        const frame = frames[args.frameId ?? 0];
        const call = frame
          ? cdp('Debugger.evaluateOnCallFrame', { callFrameId: frame.callFrameId, expression: args.expression })
          : cdp('Runtime.evaluate', { expression: args.expression });
        const { result, exceptionDetails } = await call;
        if (exceptionDetails) return respond(request, {}, exceptionDetails.exception?.description?.split('\n')[0] ?? exceptionDetails.text);
        return respond(request, { result: show(result), variablesReference: reference(result) });
      }
      case 'continue': respond(request, { allThreadsContinued: true }); return void cdp('Debugger.resume');
      case 'next': respond(request); return void cdp('Debugger.stepOver');
      case 'stepIn': respond(request); return void cdp('Debugger.stepInto');
      case 'stepOut': respond(request); return void cdp('Debugger.stepOut');
      case 'pause': respond(request); return void cdp('Debugger.pause');
      case 'disconnect':
        respond(request);
        if (child) child.kill();
        return void setTimeout(() => process.exit(0), 50);
      default: return respond(request);
    }
  } catch (error) {
    respond(request, {}, String(error.message ?? error));
  }
}

let buffer = Buffer.alloc(0);
process.stdin.on('data', (data) => {
  buffer = Buffer.concat([buffer, data]);
  for (;;) {
    const end = buffer.indexOf('\r\n\r\n');
    if (end < 0) return;
    const length = Number(/Content-Length: (\d+)/i.exec(buffer.slice(0, end).toString())?.[1]);
    if (!length || buffer.length < end + 4 + length) return;
    const body = buffer.slice(end + 4, end + 4 + length).toString();
    buffer = buffer.slice(end + 4 + length);
    handle(JSON.parse(body));
  }
});
process.stdin.on('end', () => { if (child) child.kill(); process.exit(0); });
process.on('exit', () => { if (child && !child.killed) child.kill(); });

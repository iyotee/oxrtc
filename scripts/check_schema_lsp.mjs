// Holds docs/oxrtc.schema.json to the real YAML language server (F22KY2): the
// server every editor's YAML support is (VS Code's Red Hat extension, Neovim,
// Helix). A document opens with the `# yaml-language-server: $schema=` comment
// pointing at the schema; the server must
//   - report a diagnostic on a typo and on an out-of-range number, and none on
//     a valid document or on a go2rtc key oxrtc does not serve;
//   - hover the summary of `api.listen`;
//   - complete the keys of `webrtc:`.
//
//   node scripts/check_schema_lsp.mjs <path of yaml-language-server's cli> [schema file]
//
// yaml-language-server is installed by npm in a scratch folder (the repository
// takes no Node dependency): `npm install yaml-language-server`, then its
// `bin/yaml-language-server` is the first argument.

import { spawn } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
import path from 'node:path';

const server = process.argv[2];
if (!server) {
  console.error('usage: node check_schema_lsp.mjs <yaml-language-server bin file> [schema file]');
  process.exit(2);
}
const schemaFile = path.resolve(process.argv[3] ?? fileURLToPath(new URL('../docs/oxrtc.schema.json', import.meta.url)));
const schemaUri = pathToFileURL(schemaFile).href;

const child = spawn(process.execPath, [server, '--stdio'], { stdio: ['pipe', 'pipe', 'inherit'] });
let buffer = Buffer.alloc(0);
let nextId = 1;
const pending = new Map();
const diagnostics = new Map();
const waiters = [];

function send(message) {
  const body = Buffer.from(JSON.stringify({ jsonrpc: '2.0', ...message }), 'utf8');
  child.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
  child.stdin.write(body);
}

function request(method, params) {
  const id = nextId++;
  send({ id, method, params });
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${method}: no answer in 20 s`)), 20000);
    pending.set(id, (message) => {
      clearTimeout(timer);
      resolve(message);
    });
  });
}

function handle(message) {
  if (message.id !== undefined && message.method === undefined) {
    pending.get(message.id)?.(message);
    pending.delete(message.id);
  } else if (message.method === 'textDocument/publishDiagnostics') {
    diagnostics.set(message.params.uri, message.params.diagnostics);
    for (const wake of waiters.splice(0)) wake();
  } else if (message.id !== undefined) {
    // A request of the server's own (workspace/configuration, client/registerCapability).
    const result = message.method === 'workspace/configuration' ? message.params.items.map(() => ({})) : null;
    send({ id: message.id, result });
  }
}

child.stdout.on('data', (chunk) => {
  buffer = Buffer.concat([buffer, chunk]);
  for (;;) {
    const end = buffer.indexOf('\r\n\r\n');
    if (end < 0) return;
    const length = Number(/Content-Length: (\d+)/i.exec(buffer.subarray(0, end).toString())?.[1]);
    if (buffer.length < end + 4 + length) return;
    const body = buffer.subarray(end + 4, end + 4 + length).toString('utf8');
    buffer = buffer.subarray(end + 4 + length);
    handle(JSON.parse(body));
  }
});

function diagnosticsOf(uri, ms = 15000) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`no diagnostics for ${uri}`)), ms);
    const check = () => {
      if (diagnostics.has(uri)) {
        clearTimeout(timer);
        resolve(diagnostics.get(uri));
      } else waiters.push(check);
    };
    check();
  });
}

const header = `# yaml-language-server: $schema=${schemaUri}\n`;
const failures = [];
const expect = (ok, what) => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
  if (!ok) failures.push(what);
};

async function open(name, text) {
  const uri = `file:///scratch/${name}.yaml`;
  send({ method: 'textDocument/didOpen', params: { textDocument: { uri, languageId: 'yaml', version: 1, text: header + text } } });
  return uri;
}

try {
  await request('initialize', {
    processId: process.pid,
    rootUri: null,
    capabilities: {
      textDocument: {
        hover: { contentFormat: ['markdown', 'plaintext'] },
        completion: { completionItem: { snippetSupport: false, documentationFormat: ['markdown', 'plaintext'] } },
        publishDiagnostics: {},
      },
      workspace: { configuration: true },
    },
  });
  send({ method: 'initialized', params: {} });
  send({ method: 'workspace/didChangeConfiguration', params: { settings: { yaml: { validate: true, hover: true, completion: true, schemaStore: { enable: false } } } } });

  // 1. a typo and an out-of-range number are diagnostics, at their lines.
  const bad = await open('bad', 'api:\n  listn: ":1984"\n  max_streams: 0\n  listen: "127.0.0.1:1984"\nrtsp:\n  max_connections: lots\n');
  const found = await diagnosticsOf(bad);
  const at = (line) => found.filter((d) => d.range.start.line === line + 1);
  expect(at(1).some((d) => /listn/.test(d.message) && /not allowed/i.test(d.message)), `a typo is a diagnostic: ${JSON.stringify(at(1).map((d) => d.message))}`);
  expect(at(2).some((d) => /minimum|below|>=/i.test(d.message)), `an out-of-range number is a diagnostic: ${JSON.stringify(at(2).map((d) => d.message))}`);
  expect(at(3).length === 0, 'a valid key on the same page is not');
  expect(at(5).some((d) => /integer|type/i.test(d.message)), `a text where a number goes is a diagnostic: ${JSON.stringify(at(5).map((d) => d.message))}`);

  // 2. a valid document, and a go2rtc file with keys oxrtc does not serve, have none.
  const good = await open('good', 'api:\n  listen: "127.0.0.1:1984"\n  username: admin\n  password: secret\nstreams:\n  cam: rtsp://127.0.0.1:8554/x\n');
  expect((await diagnosticsOf(good)).length === 0, 'a valid document has no diagnostic');
  const go2rtc = await open('go2rtc', 'api:\n  listen: ":1984"\n  static_dir: www\nrtsp:\n  default_query: video\n  pkt_size: 1200\nexec:\n  allow_paths: [ffmpeg]\nhomekit:\n  cam:\n    pin: 12345678\n');
  const go2rtcFound = await diagnosticsOf(go2rtc);
  expect(go2rtcFound.every((d) => d.severity > 1), `a go2rtc key oxrtc does not serve is never an error: ${JSON.stringify(go2rtcFound.map((d) => d.message))}`);

  // 3. hover on `listen` gives the summary.
  const hover = await request('textDocument/hover', { textDocument: { uri: good }, position: { line: 2, character: 4 } });
  const shown = JSON.stringify(hover.result?.contents ?? '');
  expect(/HTTP API/.test(shown), `hover on api.listen: ${shown.slice(0, 160)}`);

  // 4. completion under `webrtc:` offers the section's keys.
  const partial = await open('partial', 'webrtc:\n  \n');
  await diagnosticsOf(partial);
  const completion = await request('textDocument/completion', { textDocument: { uri: partial }, position: { line: 2, character: 2 } });
  const items = (completion.result?.items ?? completion.result ?? []).map((item) => item.label);
  const wanted = ['listen', 'candidates', 'ice_servers', 'max_sessions'];
  expect(wanted.every((w) => items.includes(w)), `completion under webrtc: offers ${wanted} among ${items.length} items: ${items.slice(0, 12)}`);
} catch (error) {
  failures.push(String(error));
  console.error(error);
}
send({ id: nextId++, method: 'shutdown', params: null });
send({ method: 'exit' });
setTimeout(() => process.exit(failures.length ? 1 : 0), 300);

// The bridge between a WebSocket and a real reovim server, driven with
// Node's own WebSocket client; the page is served.

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import {
  existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import { decode, encode } from '../../target/browser/sdk/typescript/wire.js';
import {
  Client, edit, rdInput, rdOutput,
} from '../../target/browser/clients/gui/client.js';
import { Ws } from '../../target/browser/apps/web/websocket.js';
import { revision } from '../../target/browser/apps/web/revision.js';
import { serve } from './bridge.mjs';

async function checkRevision(t, url) {
  const carrier = new Ws(url);
  await carrier.connect();
  const client = await Client.connect(carrier);
  const file = await client.resolve('/module/fs/root/note');
  const open = await client.resolve('/module/text/open');
  const [, made] = await client.callByName(open, 'open', rdInput(file));
  const buffer = rdOutput(made);
  const read = t.mock.method(client, 'callByName');
  assert.equal(await revision(client, buffer), 'r1');
  await client.callByName(buffer, 'replace', edit(0, 0, 'x'));
  assert.equal(await revision(client, buffer), 'r2[+]');
  await client.callByName(buffer, 'undo', new Uint8Array());
  assert.equal(await revision(client, buffer), 'r1');
  assert.deepEqual(read.mock.calls.map((call) => call.arguments[1]),
    ['current', 'replace', 'current', 'undo', 'current']);
}

async function checkPage(t, port, path) {
  const text = { value: '' };
  let painted = Promise.withResolvers();
  const status = { set textContent(line) { painted.resolve(line); } };
  globalThis.document = { getElementById: id => ({ text, status })[id] };
  globalThis.location = { host: `127.0.0.1:${port}`, search: '?file=page' };
  t.after(() => {
    delete globalThis.document;
    delete globalThis.location;
  });
  // Only the current action may paint the next label. Keep polling idle.
  t.mock.method(globalThis, 'setInterval', () => {});
  const calls = t.mock.method(Client.prototype, 'callByName');
  async function shown(rev, visible, saved) {
    const line = await painted.promise;
    painted = Promise.withResolvers();
    assert.equal(text.value, visible);
    assert.equal(readFileSync(path, 'utf8'), saved);
    assert.equal(line, `page  ${rev}   Ctrl-S save  Ctrl-Z undo  Ctrl-Y redo`);
    assert.equal(calls.mock.calls.at(-1).arguments[1], 'current');
  }
  function press(key) {
    let handled = false;
    text.onkeydown({
      ctrlKey: true, key, preventDefault() { handled = true; },
    });
    assert.ok(handled);
  }

  await import('../../target/browser/apps/web/edit.js');
  await shown('r1', 'first\n', 'first\n');
  text.value = 'other\n';
  text.oninput();
  await shown('r2[+]', 'other\n', 'first\n');
  press('s');
  await shown('r2', 'other\n', 'other\n');
  press('z');
  await shown('r1[+]', 'first\n', 'other\n');
  press('y');
  await shown('r2', 'other\n', 'other\n');
  press('z');
  await shown('r1[+]', 'first\n', 'other\n');
  text.value = 'third\n';
  text.oninput();
  await shown('r3[+]', 'third\n', 'other\n');
  press('s');
  await shown('r3', 'third\n', 'third\n');
  assert.ok(calls.mock.calls.every(call => call.arguments[1] !== 'tree'));
}

const root = new URL('../../', import.meta.url).pathname;
const bin = join(root, 'target/debug/reovim');

test('a WebSocket reaches the server through the bridge', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'reovim-web-'));
  const socket = join(dir, 's');
  writeFileSync(join(dir, 'note'), 'first\n');
  const page = join(dir, 'page');
  writeFileSync(page, 'first\n');
  const child = spawn(bin, ['server', '--socket', socket, '--root', dir], { stdio: 'ignore' });
  for (let tries = 0; !existsSync(socket) && tries < 300; tries += 1) await new Promise((r) => setTimeout(r, 10));
  const server = serve({ socket, port: 0 });
  await new Promise((r) => server.on('listening', r));
  const port = server.address().port;
  try {
    const html = await (await fetch(`http://127.0.0.1:${port}/?file=note`)).text();
    assert.ok(html.includes('/js/apps/web/edit.js'));
    assert.equal((await fetch(`http://127.0.0.1:${port}/js/../x`)).status, 404);

    const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
    ws.binaryType = 'arraybuffer';
    await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
    const ask = (seq, message) => new Promise((resolve) => {
      ws.onmessage = (event) => resolve(decode(new Uint8Array(event.data)));
      ws.send(encode(seq, message));
    });
    const connected = await ask(1n, { kind: 'connect', credential: new Uint8Array() });
    assert.equal(connected[1].reply.out.kind, 'rds');
    const lookup = await ask(2n, { kind: 'request', op: { kind: 'lookup', rd: 0n, name: 'module' } });
    assert.deepEqual(lookup, [2n, { kind: 'reply', reply: { kind: 'ok', out: { kind: 'rd', rd: 4n } } }]);
    ws.close();
    await checkRevision(t, `ws://127.0.0.1:${port}/ws`);
    await t.test('the page marks changes on either side of a save',
      { timeout: 10_000 }, t => checkPage(t, port, page));
  } finally {
    server.close();
    child.kill();
    rmSync(dir, { recursive: true, force: true });
  }
});

// The Client against a real reovim server over its Unix socket:
// walkthrough 1 from Node, and a cut link taken up again.

import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import { decodeValue, field, show } from '../../target/browser/sdk/typescript/value.js';
import {
  Client, Fault, READ, WRITE, edit, rdInput, rdOutput,
} from '../../target/browser/clients/gui/client.js';
import { Socket } from './socket.mjs';
import {
  MAX_FRAME_BYTES, decode, encode,
} from '../../target/browser/sdk/typescript/wire.js';

const root = new URL('../../', import.meta.url).pathname;
const bin = join(root, 'target/debug/reovim');

/** A server over a directory of its own; `stop` ends it. */
async function server() {
  // Always, a build that is fresh being nothing: a binary left from
  // before the wire moved speaks another wire.
  execFileSync('cargo', ['build', '-p', 'reovim'], { cwd: root, stdio: 'inherit' });
  const dir = mkdtempSync(join(tmpdir(), 'reovim-gui-'));
  const socket = join(dir, 's');
  writeFileSync(join(dir, 'note'), 'first\n');
  const child = spawn(bin, ['server', '--socket', socket, '--root', dir], { stdio: 'ignore' });
  const carrier = new Socket(socket);
  for (let tries = 0; ; tries += 1) {
    try {
      await carrier.connect();
      break;
    } catch (error) {
      if (tries > 200) throw error;
      await new Promise((r) => setTimeout(r, 10));
    }
  }
  return {
    dir, socket, carrier,
    disk: (name) => readFileSync(join(dir, name), 'utf8'),
    stop() { child.kill(); rmSync(dir, { recursive: true, force: true }); },
  };
}

const text = (s) => new TextEncoder().encode(s);
const utf8 = (b) => new TextDecoder().decode(b);

test('walkthrough 1 from Node through a real server', async () => {
  const s = await server();
  try {
    const client = await Client.connect(s.carrier, text('web'));
    await client.capability(text('web'));
    const file = await client.resolve('/module/fs/root/note');
    const open = await client.resolve('/module/text/open');
    const [, made] = await client.callByName(open, 'open', rdInput(file));
    const buffer = rdOutput(made);
    const h = await client.open(buffer, READ | WRITE);
    await client.watch(h, true);
    await client.since();
    assert.equal(utf8(await client.readWhole(h)), 'first\n');

    await client.callByName(buffer, 'replace', edit(0, 0, 'x'));
    assert.equal(utf8(await client.readWhole(h)), 'xfirst\n');
    const events = await client.since();
    assert.ok(events.some((e) => e.rd === buffer && e.kind === 'modify'));
    const [method, bytes] = await client.callByName(buffer, 'tree', new Uint8Array());
    const tree = decodeValue(method.output, bytes);
    assert.equal(field(tree, 'head')?.value, 2n);
    assert.equal(show(tree), '{nodes=[{id=1 parent=0 label=open} {id=2 parent=1 label=replace}] head=2 published=1}');

    await client.callByName(buffer, 'undo', new Uint8Array());
    assert.equal(utf8(await client.readWhole(h)), 'first\n');
    await client.callByName(buffer, 'redo', new Uint8Array());
    assert.equal(s.disk('note'), 'first\n', 'disk waits for save');
    await client.callByName(buffer, 'save', new Uint8Array());
    assert.equal(s.disk('note'), 'xfirst\n');
    await assert.rejects(client.callByName(buffer, 'nothing', new Uint8Array()), (e) => e instanceof Fault && e.kind === 'usage');
    await assert.rejects(client.resolve('/module/none'), (e) => e instanceof Fault && e.cause === 'invalid');

    // The link is cut; the named Client goes on with its handle.
    s.carrier.end();
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(utf8(await client.readWhole(h)), 'xfirst\n');
    await client.close(h);
  } finally {
    s.stop();
  }
});

test('completed Busy is terminal after Pending', async () => {
  const replies = [
    { kind: 'ok', out: { kind: 'rds', rds: [1n, 2n] } },
    { kind: 'pending', token: 7n },
    { kind: 'pending', token: 7n },
    { kind: 'err', cause: 'busy' },
  ];
  const asked = [];
  const carrier = {
    async exchange(bytes) {
      const [seq, message] = decode(bytes);
      if (message.kind === 'request') asked.push(message.op);
      const reply = replies.shift();
      assert.notEqual(reply, undefined, 'request after terminal reply');
      return encode(seq, { kind: 'reply', reply });
    },
    async reconnect() { throw new Error('unexpected reconnect'); },
  };
  const client = await Client.connect(carrier);
  await assert.rejects(client.read(3n, 0n, 1),
    (error) => error instanceof Fault && error.cause === 'busy');
  assert.deepEqual(asked, [
    { kind: 'read', h: 3n, at: 0n, len: 1 },
    { kind: 'ask', token: 7n }, { kind: 'ask', token: 7n },
  ]);
});

test('repeated Pending asks finish without recursive polling', async () => {
  let remaining = 10000;
  const carrier = {
    async exchange(bytes) {
      const [seq, message] = decode(bytes);
      let reply;
      if (message.kind === 'connect') {
        reply = { kind: 'ok', out: { kind: 'rds', rds: [1n, 2n] } };
      } else if (message.op.kind === 'read' || remaining-- > 0) {
        reply = { kind: 'pending', token: 7n };
      } else {
        reply = { kind: 'ok', out: { kind: 'bytes', bytes: new Uint8Array([42]) } };
      }
      return encode(seq, { kind: 'reply', reply });
    },
    async reconnect() { throw new Error('unexpected reconnect'); },
  };
  const client = await Client.connect(carrier);
  assert.deepEqual(await client.read(3n, 0n, 1), new Uint8Array([42]));
});


test('local oversize is typed Invalid without sending or losing the link',
  async () => {
    const asked = [];
    const carrier = {
      async exchange(bytes) {
        const [seq, message] = decode(bytes);
        asked.push([seq, message]);
        const out = message.kind === 'connect'
          ? { kind: 'rds', rds: [1n, 2n] }
          : { kind: 'rd', rd: 42n };
        return encode(seq, { kind: 'reply', reply: { kind: 'ok', out } });
      },
      async reconnect() { throw new Error('unexpected reconnect'); },
    };
    const client = await Client.connect(carrier);
    await assert.rejects(
      client.call(3n, 7n, 0, new Uint8Array(MAX_FRAME_BYTES)),
      (error) => error instanceof Fault
        && error.kind === 'kernel' && error.cause === 'invalid');
    assert.deepEqual(asked, [[1n, {
      kind: 'connect', credential: new Uint8Array(),
    }]]);
    assert.equal(await client.lookup(0n, 'sys'), 42n);
    assert.deepEqual(asked[1], [2n, {
      kind: 'request', op: { kind: 'lookup', rd: 0n, name: 'sys' },
    }]);
  });

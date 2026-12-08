// Offline tests for the installer Worker's measured download door.
//
//   node --test scripts/test-cloudflare-worker.mjs
//
// The Worker is a module script; Node treats a .js file without "type":
// "module" as CommonJS, so the test loads a temporary .mjs copy. Nothing here
// touches the network: telemetry is captured through a stubbed fetch and R2 is
// an in-memory bucket.

import assert from 'node:assert/strict';
import { readFile, rm, writeFile } from 'node:fs/promises';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

const sourcePath = fileURLToPath(new URL('./cloudflare-worker.js', import.meta.url));
const copyPath = sourcePath.replace(/\.js$/, '.worker-under-test.mjs');
await writeFile(copyPath, await readFile(sourcePath));
const { default: worker } = await import(pathToFileURL(copyPath));
await rm(copyPath);

const TELEMETRY = 'https://apexshot.org/api/download-telemetry';
const realFetch = globalThis.fetch;
let telemetry = [];

globalThis.fetch = async (input, init) => {
  const url = typeof input === 'string' ? input : input.url;
  if (url.startsWith(TELEMETRY)) {
    telemetry.push({ url, payload: JSON.parse(init.body) });
    return new Response('{}', { status: 200 });
  }
  return realFetch(input, init);
};

const INSTALLER = 'v0.4.0/ApexShot-0.4.0-setup.exe';
const DEB = 'v0.4.0/apexshot_0.4.0-1_amd64.deb';

function fakeBucket(objects, latest) {
  return {
    async get(key, options) {
      if (key === 'latest') {
        return latest
          ? { text: async () => latest, body: null, size: latest.length }
          : null;
      }
      const entry = objects[key];
      if (!entry) return null;
      const bytes = new TextEncoder().encode(entry);
      let offset = 0;
      let length = bytes.byteLength;
      const range = options?.range?.get?.('range');
      const match = typeof range === 'string' ? range.match(/^bytes=(\d+)-(\d*)$/) : null;
      if (match) {
        offset = Number(match[1]);
        const last = match[2] === '' ? bytes.byteLength - 1 : Number(match[2]);
        length = Math.min(last, bytes.byteLength - 1) - offset + 1;
      }
      return {
        body: new Response(bytes.slice(offset, offset + length)).body,
        size: bytes.byteLength,
        httpEtag: '"test-etag"',
        range: match ? { offset, length } : undefined,
        writeHttpMetadata(headers) {
          headers.set('content-type', 'application/octet-stream');
        },
      };
    },
    async list({ prefix = '' } = {}) {
      return {
        objects: Object.entries(objects)
          .filter(([key]) => key.startsWith(prefix))
          .map(([key, value]) => ({ key, size: value.length })),
        truncated: false,
        delimitedPrefixes: [],
      };
    },
  };
}

function makeRequest(path, options = {}) {
  const {
    method = 'GET',
    userAgent = 'ApexShot/0.4.0',
    ip = '203.0.113.7',
    range,
    cf = { country: 'KE', asn: 33771, asOrganization: 'Safaricom' },
  } = options;
  const headers = new Headers({ 'user-agent': userAgent, 'cf-connecting-ip': ip });
  if (range) headers.set('range', range);
  return { method, url: `https://apexshot.org${path}`, headers, cf };
}

function context() {
  const pending = [];
  return { ctx: { waitUntil: (promise) => pending.push(promise) }, settle: () => Promise.all(pending) };
}

async function call(path, options) {
  telemetry = [];
  const { ctx, settle } = context();
  const env = {
    RELEASES: fakeBucket(
      { [INSTALLER]: 'installer-bytes', [DEB]: 'deb-bytes' },
      'v0.4.0',
    ),
    DOWNLOAD_DEDUPE_SALT: 'test-salt',
  };
  const response = await worker.fetch(makeRequest(path, options), env, ctx);
  await settle();
  return { response, events: telemetry.map((entry) => entry.payload) };
}

const isHash = (value) => typeof value === 'string' && /^[0-9a-f]{32}$/.test(value);

test('an update download is streamed and counted as an update', async () => {
  const { response, events } = await call(`/dl/${INSTALLER}`);
  assert.equal(response.status, 200);
  assert.equal(await response.text(), 'installer-bytes');
  assert.equal(events.length, 1);
  const event = events[0];
  assert.equal(event.event, 'download_started');
  assert.equal(event.script, 'mirror');
  assert.equal(event.distro, 'windows');
  assert.equal(event.channel, 'update');
  assert.equal(event.ua_class, 'app');
  assert.equal(event.version, '0.4.0');
  assert.equal(event.asset_type, 'windows_installer');
  assert.equal(event.asset_name, 'ApexShot-0.4.0-setup.exe');
  assert.equal(event.country, 'KE');
  assert.equal(event.asn, 33771);
  assert.equal(event.as_org, 'Safaricom');
  assert.ok(isHash(event.dedupe_id));
});

test('the address never reaches telemetry', async () => {
  const { events } = await call(`/dl/${INSTALLER}`);
  assert.equal(JSON.stringify(events).includes('203.0.113.7'), false);
});

test('a browser download is counted as an install', async () => {
  const { events } = await call(`/dl/${INSTALLER}`, {
    userAgent:
      'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36',
  });
  assert.equal(events.length, 1);
  assert.equal(events[0].channel, 'install');
  assert.equal(events[0].ua_class, 'browser');
});

test('the same client keeps one id, another client gets another', async () => {
  const first = await call(`/dl/${INSTALLER}`);
  const second = await call(`/dl/${INSTALLER}`);
  assert.equal(first.events[0].dedupe_id, second.events[0].dedupe_id);
  const other = await call(`/dl/${INSTALLER}`, { ip: '198.51.100.9' });
  assert.notEqual(first.events[0].dedupe_id, other.events[0].dedupe_id);
});

test('a resumed transfer is not counted twice', async () => {
  const { response, events } = await call(`/dl/${INSTALLER}`, { range: 'bytes=4-' });
  assert.equal(response.status, 206);
  assert.equal(response.headers.get('content-range'), 'bytes 4-14/15');
  assert.equal(await response.text(), 'aller-bytes');
  assert.equal(events.length, 0);
});

test('a segmented update counts its probe, not its pieces', async () => {
  const probe = await call(`/dl/${INSTALLER}`, { range: 'bytes=0-0' });
  assert.equal(probe.response.status, 206);
  assert.equal(probe.response.headers.get('content-range'), 'bytes 0-0/15');
  assert.equal(await probe.response.text(), 'i');
  assert.equal(probe.events.length, 1);
  assert.equal(probe.events[0].channel, 'update');

  const piece = await call(`/dl/${INSTALLER}`, { range: 'bytes=0-3' });
  assert.equal(piece.response.status, 206);
  assert.equal(piece.response.headers.get('content-range'), 'bytes 0-3/15');
  assert.equal(piece.events.length, 0);
});

test('bots are served but not counted', async () => {
  const { response, events } = await call(`/dl/${INSTALLER}`, {
    userAgent: 'Googlebot/2.1 (+http://www.google.com/bot.html)',
  });
  assert.equal(response.status, 200);
  assert.equal(events.length, 0);
});

test('non-Windows assets pass through without counting', async () => {
  const { response, events } = await call(`/dl/${DEB}`, {
    userAgent: 'Debian APT-HTTP/1.3',
  });
  assert.equal(response.status, 200);
  assert.equal(await response.text(), 'deb-bytes');
  assert.equal(events.length, 0);
});

test('a missing mirror object falls back to GitHub', async () => {
  telemetry = [];
  const { ctx, settle } = context();
  const env = { RELEASES: fakeBucket({}, 'v0.4.0'), DOWNLOAD_DEDUPE_SALT: 'test-salt' };
  const response = await worker.fetch(makeRequest('/dl/v0.4.0/ApexShot-0.4.0-setup.exe'), env, ctx);
  await settle();
  assert.equal(response.status, 302);
  assert.equal(
    response.headers.get('location'),
    'https://github.com/apex-shot/apexshot/releases/download/v0.4.0/ApexShot-0.4.0-setup.exe',
  );
});

test('a path outside a release tag is rejected', async () => {
  const { response } = await call('/dl/main/ApexShot-setup.exe');
  assert.equal(response.status, 404);
});

test('the website door records the same attribution fields', async () => {
  const { response, events } = await call('/download/windows', {
    userAgent:
      'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36',
  });
  assert.equal(response.status, 302);
  assert.equal(events.length, 1);
  assert.equal(events[0].script, 'website');
  assert.equal(events[0].asset_type, 'windows_installer');
  assert.equal(events[0].ua_class, 'browser');
  assert.ok(isHash(events[0].dedupe_id));
});

test('without the hashing secret the download still works', async () => {
  telemetry = [];
  const { ctx, settle } = context();
  const env = { RELEASES: fakeBucket({ [INSTALLER]: 'installer-bytes' }, 'v0.4.0') };
  const response = await worker.fetch(makeRequest(`/dl/${INSTALLER}`), env, ctx);
  await settle();
  assert.equal(response.status, 200);
  assert.equal(await response.text(), 'installer-bytes');
  assert.equal(telemetry.length, 1);
  assert.equal(telemetry[0].payload.dedupe_id, null);
});

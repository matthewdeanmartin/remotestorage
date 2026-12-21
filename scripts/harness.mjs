import { spawn, spawnSync } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createServer } from 'node:net';
import { once } from 'node:events';

export const password = 'household-browser-test-password';
const binary = resolve(process.env.CARGO_TARGET_DIR || 'target', 'debug', process.platform === 'win32' ? 'remotestorage.exe' : 'remotestorage');
const delay = (ms) => new Promise((r) => setTimeout(r, ms));

export async function startServer({ seedUsers = ['alice', 'bob'] } = {}) {
  const dir = await mkdtemp(join(tmpdir(), 'remotestorage-js-'));
  const bindings = {};
  for (const [key,host] of Object.entries({RS:'127.0.0.10',RS_STORAGE:'127.0.0.2',RS_NOTES:'127.0.0.3',RS_AUTHOR:'127.0.0.4',RS_PUBLISH:'127.0.0.1',RS_LEGACY:'127.0.0.1'})) {
    const reserve=createServer();reserve.listen(0,host);await once(reserve,'listening');const port=reserve.address().port;await new Promise(r=>reserve.close(r));bindings[key]={addr:`${host}:${port}`,origin:`http://${host}:${port}`};
  }
  const base=bindings.RS.origin,storageBase=bindings.RS_STORAGE.origin,notesBase=bindings.RS_NOTES.origin,authorBase=bindings.RS_AUTHOR.origin,publishBase=bindings.RS_PUBLISH.origin,legacyBase=bindings.RS_LEGACY.origin;
  const env={...process.env,RS_DATA:dir,RS_PASSWORD:password};
  for(const [key,value] of Object.entries(bindings)){env[`${key}_ADDR`]=value.addr;env[`${key}_ORIGIN`]=value.origin;}
  for (const key of Object.keys(env)) if (key.startsWith('RS_MASTODON_')) delete env[key];
  for (const name of seedUsers) {
    const result = spawnSync(binary, ['add-user', name], { env, encoding: 'utf8', windowsHide: true });
    if (result.status !== 0) throw Error(`Account fixture failed: ${result.stderr}`);
  }
  delete env.RS_PASSWORD;
  const child = spawn(binary, ['serve'], { env, windowsHide: true, stdio: ['ignore', 'ignore', 'pipe'] });
  let error = ''; child.stderr.on('data', (data) => { error += data.toString('utf8'); });
  const stop = async () => {
    if (child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, 'exit'); }
    await rm(dir, { recursive: true, force: true });
  };
  try {
    for (let i = 0; i < 100; i++) {
      if (child.exitCode !== null) throw Error(`Server failed: ${error}`);
      try { if ((await fetch(`${base}/health`)).ok) return { base, storageBase, notesBase, authorBase, publishBase, legacyBase, stop }; } catch { /* startup */ }
      await delay(50);
    }
    throw Error('Server startup timed out');
  } catch (e) { await stop(); throw e; }
}

export async function grant(base, scope = 'notes:rw') {
  const login = await fetch(`${base}/login`, { method: 'POST', redirect: 'manual', headers: { Origin: base, 'Content-Type': 'application/x-www-form-urlencoded' }, body: new URLSearchParams({ username: 'alice', password }) });
  if (login.status !== 303) throw Error(`Login returned ${login.status}`);
  const cookie = login.headers.get('set-cookie').split(';')[0];
  const account = await (await fetch(`${base}/account`, { headers: { Cookie: cookie } })).text();
  const csrf = account.match(/name=csrf value='([^']+)'/)[1];
  const consent = await fetch(`${base}/oauth/alice`, { method: 'POST', redirect: 'manual', headers: { Origin: base, Cookie: cookie, 'Content-Type': 'application/x-www-form-urlencoded' }, body: new URLSearchParams({ redirect_uri: `https://independent-app.example/callback`, client_id: 'deliberately-ignored', response_type: 'token', scope, csrf, decision: 'allow' }) });
  if (consent.status !== 303) throw Error(`Consent returned ${consent.status}`);
  return new URLSearchParams(new URL(consent.headers.get('location')).hash.slice(1)).get('access_token');
}

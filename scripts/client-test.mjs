import assert from 'node:assert/strict';
import RemoteStorage from 'remotestoragejs';
import { startServer, grant } from './harness.mjs';

const server = await startServer();
let rs;
try {
  const token = await grant(server.base);
  const jrd = await (await fetch(`${server.base}/.well-known/webfinger?resource=${encodeURIComponent(`acct:alice@${new URL(server.base).host}`)}`)).json();
  const link = jrd.links.find((l) => l.rel === 'http://tools.ietf.org/id/draft-dejong-remotestorage');
  assert.ok(link);
  rs = new RemoteStorage({ modules: [], discovery: { allowPrivateAddresses: true } });
  await new Promise((resolve, reject) => { rs.on('ready', resolve); rs.on('error', reject); });
  rs.stopSync();
  const discovered = await RemoteStorage.Discover(`alice@${new URL(server.base).host}`);
  assert.equal(discovered.href, link.href);
  assert.equal(discovered.storageApi, link.properties['http://remotestorage.io/spec/version']);
  rs.access.claim('notes', 'rw');
  rs.remote.configure({ userAddress: `alice@${new URL(server.base).host}`, href: link.href, storageApi: link.properties['http://remotestorage.io/spec/version'], token, properties: link.properties });
  const first = await rs.remote.put('/notes/client.txt', 'hello from remoteStorage.js 🌍', 'text/plain; charset=utf-8', { ifNoneMatch: '*' });
  assert.equal(first.statusCode, 201);
  assert.ok(first.revision);
  const read = await rs.remote.get('/notes/client.txt');
  assert.equal(read.statusCode, 200);
  assert.equal(read.body, 'hello from remoteStorage.js 🌍');
  assert.equal(read.revision, first.revision);
  const listing = await rs.remote.get('/notes/');
  assert.equal(listing.statusCode, 200);
  assert.ok(listing.body['client.txt']);
  const unchanged = await rs.remote.get('/notes/client.txt', { ifNoneMatch: first.revision });
  assert.equal(unchanged.statusCode, 304);
  const stale = await rs.remote.put('/notes/client.txt', 'stale', 'text/plain', { ifMatch: 'wrong' });
  assert.equal(stale.statusCode, 412);
  const second = await rs.remote.put('/notes/client.txt', 'updated', 'text/plain', { ifMatch: first.revision });
  assert.equal(second.statusCode, 200);
  assert.notEqual(second.revision, first.revision);
  const removed = await rs.remote.delete('/notes/client.txt', { ifMatch: second.revision });
  assert.ok([200, 204].includes(removed.statusCode));
  assert.equal((await rs.remote.get('/notes/client.txt')).statusCode, 404);
  console.log('PASS: remoteStorage.js 2.0.0-beta.10 discovery metadata, folder parsing, UTF-8, versions, conditional updates, deletion');
} finally {
  if (rs) { rs.stopSync(); await rs.disconnect(); }
  await server.stop();
}

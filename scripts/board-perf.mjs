// Read-only, verified HTTP/2. Use a pinned address to exclude mDNS latency.
import { connect } from 'node:http2';
import { readFileSync } from 'node:fs';
import { performance } from 'node:perf_hooks';

const host = 'remotestorage.local';
const ca = readFileSync(new URL('../certs/household-ca.crt', import.meta.url));
const address = process.env.RS_BOARD_IP || host;
const now = () => Math.round(performance.now());
const health = '/.well-known/ops/health';

function probe(client, path = health) {
  const start = now();
  return new Promise((resolve, reject) => {
    const stream = client.request({ ':path': path, ':authority': host });
    const timer = setTimeout(() => stream.destroy(new Error('request timeout')), 10000);
    let body = '', status;
    stream.on('response', headers => { status = headers[':status']; });
    stream.setEncoding('utf8');
    stream.on('data', chunk => { body += chunk; });
    stream.on('error', reject);
    stream.on('close', () => {
      clearTimeout(timer);
      if (!stream.readableEnded) reject(new Error('closed early'));
    });
    stream.on('end', () => {
      try {
        if (status !== 200) throw new Error(String(status));
        const result = { ms: now() - start };
        if (path === health) {
          const data = JSON.parse(body);
          result.status = data.status;
          result.build = data.build;
          result.failures = data.checks.filter(c => c.status === 'fail').map(c => c.id);
          for (const c of data.checks)
            if (['wifi.signal', 'heap.internal', 'heap.allocations', 'server'].includes(c.id))
              result[c.id] = c.value;
        }
        resolve(result);
      } catch (err) { reject(err); }
    });
  });
}

async function visit(start, work, session) {
  const c = connect('https://' + address, { ca, servername: host, session });
  try {
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => c.destroy(new Error('connect timeout')), 15000);
      c.once('connect', () => { clearTimeout(timer); resolve(); });
      c.once('close', () => { clearTimeout(timer); reject(new Error('closed')); });
      c.on('error', reject);
    });
    if (c.alpnProtocol !== 'h2') throw new Error('no h2');
    const connectMs = now() - start;
    const reused = c.socket.isSessionReused();
    const first = await probe(c);
    const row = { reused, connectMs, total: now() - start, ...first };
    if (work) await work(c, row);
    return row;
  } catch (err) { return { error: err.message, total: now() - start }; }
  finally { c.destroy(); }
}

let ticket;
for (let i = 0; i < 4; i++) {
  console.log(JSON.stringify(await visit(now(), i ? null : async (c, row) => {
    ticket = c.socket.getSession();
    row.warm = [];
    for (let j = 0; j < 20; j++) row.warm.push((await probe(c)).ms);
    row.mixed = await Promise.all(Array.from({length: 8}, (_, k) =>
      probe(c, k % 2 ? '/health' : health).then(r => r.ms)));
  })));
}
if (ticket) {
  for (let i = 0; i < 4; i++) {
    console.log(JSON.stringify({ resumption: await visit(now(), null, ticket) }));
  }
}

// Only repeat once every client has either received its first answer or
// failed. An early refusal shouldn't cause a 12-second wait for everyone.
for (const users of [4, 8, 12]) {
  const start = now();
  let release;
  const held = new Promise(resolve => { release = resolve; });
  let ready = 0;
  function arrive() {
    if (++ready === users) release();
  }
  const rows = await Promise.all(Array.from({ length: users }, async () => {
    let arrived = false;
    const result = await visit(start, async (c, row) => {
      arrived = true;
      arrive();
      await held;
      try { row.repeat = (await probe(c)).ms; } catch { row.repeat = 'failed'; }
    });
    if (!arrived) arrive();
    return result;
  }));
  const first = rows.filter(r => !r.error);
  const repeat = first.filter(r => Number.isFinite(r.repeat));
  console.log(JSON.stringify({
    users, first: first.length, repeat: repeat.length,
    lastMs: first.length ? Math.max(...first.map(r => r.total)) : null, rows,
  }));
}

// How responsive is a persistent monitor while six new clients arrive?
const monitor = await visit(now(), async (c, row) => {
  const start = now();
  const clients = Promise.all(Array.from({ length: 6 }, () => visit(start)));
  row.msList = [];
  while (now() - start < 7000) {
    try {
      row.msList.push((await probe(c)).ms);
    } catch {
      row.msList.push('failed');
      break;
    }
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  row.clients = (await clients).map(r => r.error || r.total);
});
console.log(JSON.stringify({ monitor }));

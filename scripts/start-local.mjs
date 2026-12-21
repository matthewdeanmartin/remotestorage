import { spawn } from 'node:child_process';
import { mkdirSync, openSync, closeSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const base = process.env.RS_ORIGIN || 'http://127.0.0.10:8100';
try {
  const response=await fetch(`${base}/manage/status`,{signal:AbortSignal.timeout(1000)});
  if(response.ok) { console.log(`Already running at ${base}`);process.exit(0); }
} catch { /* Start the requested local server. */ }
mkdirSync(resolve(root,'.local'),{recursive:true});
const log=openSync(resolve(root,'.local/server.log'),'a');
const binary=resolve(process.env.CARGO_TARGET_DIR || resolve(root,'target'),'debug',process.platform==='win32'?'remotestorage.exe':'remotestorage');
const child=spawn(binary,['serve'],{cwd:root,env:process.env,detached:true,windowsHide:true,stdio:['ignore',log,log]});
child.on('error',error=>{console.error(error.message);process.exitCode=1;});
child.unref();closeSync(log);
writeFileSync(resolve(root,'.local/server.pid'),`${child.pid}\n`,'utf8');
for(let i=0;i<100;i++) {
  try {const response=await fetch(`${base}/manage/status`,{signal:AbortSignal.timeout(1000)});if(response.ok){console.log(`Running at ${base}; first-run setup: ${(await response.json()).setup_required}`);process.exit(0);}} catch { /* startup */ }
  await new Promise(resolve=>setTimeout(resolve,100));
}
throw Error('Server did not become ready; inspect .local/server.log');

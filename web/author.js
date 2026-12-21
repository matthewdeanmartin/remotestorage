import {configuration,MiniStorage} from './mini-client.js';
const element=id=>document.getElementById(id);
const config=configuration();const client=new MiniStorage(config,'author','/author','www:rw');
element('manager-link').href=config.manager_origin;
const message=text=>{element('author-status').textContent=text;};
const safely=fn=>async()=>{try{await fn();}catch(error){message(error.message);}};
let version=null,pending=null;
const starter='<!doctype html>\n<html lang="en">\n<meta charset="utf-8">\n<title>My little website</title>\n<style>body{font:20px system-ui;max-width:650px;margin:60px auto;padding:20px;color:#294638;background:#f5f7f2}h1{font-size:48px}</style>\n<h1>Hello from my storage.</h1>\n<p>This is my own little page, written in an app and hosted from my household storage.</p>\n</html>';
element('html-source').value=starter;
function preview(){element('html-preview').srcdoc=element('html-source').value;}preview();
function ready(){if(pending)throw Error('Confirm the suggested storage first.');if(!client.get('token'))throw Error('Connect storage first.');}
function publicLink(){element('published-link').href=`${config.publish_origin}/${encodeURIComponent(client.get('user'))}/`;element('published-link').hidden=false;}
async function load(){
  ready();const response=await client.request('public/www/default/index.html',{cache:'no-store'});
  if(response.status===404){version=null;element('published-link').hidden=true;message('No page saved yet. Edit the starter page, then Save & publish.');return;}
  if(!response.ok)throw Error(`Storage returned ${response.status}. Reconnect if access was revoked.`);
  element('html-source').value=await response.text();version=response.headers.get('ETag');preview();publicLink();message('Loaded your saved page.');
}
element('author-connect').onclick=safely(()=>client.begin(element('author-user').value));
element('accept-launch').onclick=safely(()=>client.begin(pending.split('@')[0]));
element('decline-launch').onclick=()=>{pending=null;element('author-launch').hidden=true;for(const id of ['author-connect','author-load','author-save'])element(id).disabled=false;message('Launch cancelled. No storage permissions were granted.');};
element('author-preview').onclick=preview;element('author-load').onclick=safely(load);
element('author-save').onclick=safely(async()=>{
  ready();const response=await client.request('public/www/default/index.html',{method:'PUT',headers:{'Content-Type':'text/html; charset=utf-8',...(version?{'If-Match':version}:{'If-None-Match':'*'})},body:element('html-source').value});
  if(response.status===412)throw Error('Another app changed this page. Copy your edits, then load the latest page before saving.');
  if(!response.ok)throw Error(`Storage returned ${response.status}. Your page was not published.`);
  version=response.headers.get('ETag');preview();publicLink();message('Saved to your storage and published. Open your page on the separate publishing origin.');
});
safely(async()=>{
  pending=client.hint();
  if(pending){element('suggested-account').textContent=pending;element('author-launch').hidden=false;for(const id of ['author-connect','author-load','author-save'])element(id).disabled=true;message('Confirm the suggested storage to continue.');return;}
  const connected=await client.complete();element('author-user').value=client.get('user')||'';if(connected)await load();
})();

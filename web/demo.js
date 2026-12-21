import {configuration,MiniStorage} from './mini-client.js';
const $=id=>document.getElementById(id);
const config=configuration();const client=new MiniStorage(config,'rs','/demo','notes:rw');
$('account-link').href=`${config.manager_origin}/account`;
let etag=null,pendingAccount=null;
const status=text=>{$('status').textContent=text;};
const run=fn=>async()=>{try{await fn();}catch(error){status(error.message);}};
async function request(method,body){
  if(pendingAccount)throw Error('Confirm the suggested storage first.');
  const headers={};if(method==='PUT'){headers['Content-Type']='text/plain; charset=utf-8';headers[etag?'If-Match':'If-None-Match']=etag||'*';}
  const response=await client.request('notes/demo.txt',{method,headers,body});
  if(response.status===412)throw Error('Another device changed this note. Load latest before saving.');
  if(response.status===404&&method==='GET'){etag=null;$('note').value='';status('No note yet. Write one and save.');return;}
  if(!response.ok)throw Error(`Storage returned ${response.status}. Reconnect if your permission expired or was revoked.`);
  etag=response.headers.get('ETag');if(method==='GET')$('note').value=await response.text();
  status(method==='PUT'?'Saved. Load latest in your other browser.':'Loaded latest note.');
}
$('connect').onclick=run(()=>client.begin($('username').value));
$('confirm-storage').onclick=run(()=>client.begin(pendingAccount.split('@')[0]));
$('cancel-storage').onclick=()=>{pendingAccount=null;$('launch-confirm').hidden=true;for(const id of ['connect','load','save'])$(id).disabled=false;status('Launch cancelled. Existing connection unchanged.');};
$('load').onclick=run(()=>request('GET'));$('save').onclick=run(()=>request('PUT',$('note').value));
$('disconnect').onclick=()=>{client.clear();etag=null;status('Disconnected. You can revoke the app grant on your account page.');};
run(async()=>{
  pendingAccount=client.hint();
  if(pendingAccount){$('launch-account').textContent=pendingAccount;$('launch-confirm').hidden=false;for(const id of ['connect','load','save'])$(id).disabled=true;status('Confirm the storage account to continue.');return;}
  const connected=await client.complete();$('username').value=client.get('user')||'';if(connected)await request('GET');
})();

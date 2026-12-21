/* Data requests use scoped bearer tokens, never owner session cookies. */
// The server prepends configuration() with the public origins for this deployment.
const encode=bytes=>btoa(String.fromCharCode(...bytes)).replaceAll('+','-').replaceAll('/','_').replaceAll('=','');
export class MiniStorage {
  constructor(config,prefix,path,scope){this.config=config;this.prefix=prefix;this.path=path;this.scope=scope;}
  get(field){return sessionStorage.getItem(`${this.prefix}_${field}`);}
  set(field,value){sessionStorage.setItem(`${this.prefix}_${field}`,value);}
  clear(){for(const key of ['token','user','verifier','state'])sessionStorage.removeItem(`${this.prefix}_${key}`);}
  storagePath(suffix){const user=this.get('user');if(!user||!this.get('token'))throw Error('Connect storage first.');return `${this.config.storage_origin}/storage/${encodeURIComponent(user)}/${suffix}`;}
  request(suffix,init={}){const headers=new Headers(init.headers);headers.set('Authorization',`Bearer ${this.get('token')}`);return fetch(this.storagePath(suffix),{...init,headers,credentials:'omit'});}
  hint(){
    const fragment=new URLSearchParams(location.hash.slice(1));if(!fragment.has('remotestorage'))return null;
    const account=fragment.get('remotestorage');history.replaceState(null,'',this.path);const at=account.lastIndexOf('@');
    if(at<1||!this.config.account_hosts.includes(account.slice(at+1))||!/^[a-z0-9-]{1,32}$/.test(account.slice(0,at)))throw Error('This local mini app only connects accounts on this household server.');return account;
  }
  async begin(user){
    if(!/^[a-z0-9-]{1,32}$/.test(user))throw Error('Enter your household username.');
    const account=`${user}@${new URL(this.config.manager_origin).host}`;
    const response=await fetch(`${this.config.storage_origin}/.well-known/webfinger?${new URLSearchParams({resource:`acct:${account}`})}`,{credentials:'omit'});
    if(!response.ok)throw Error('Could not discover this household account.');
    const record=await response.json();const link=record.links.find(l=>l.rel==='http://tools.ietf.org/id/draft-dejong-remotestorage');const props=link?.properties||{};
    if(link?.href!==`${this.config.storage_origin}/storage/${user}`||props['http://tools.ietf.org/html/rfc6749#section-3.1']!==`${this.config.manager_origin}/oauth/${user}`||props['http://tools.ietf.org/html/rfc6749#section-3.2']!==`${this.config.storage_origin}/oauth/token`)throw Error('Storage discovery did not match this household server.');
    const verifier=encode(crypto.getRandomValues(new Uint8Array(32))),state=encode(crypto.getRandomValues(new Uint8Array(32)));
    const challenge=encode(new Uint8Array(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(verifier))));
    this.clear();this.set('user',user);this.set('verifier',verifier);this.set('state',state);
    const params=new URLSearchParams({response_type:'code',client_id:location.origin,redirect_uri:`${location.origin}${this.path}`,scope:this.scope,state,code_challenge:challenge,code_challenge_method:'S256'});
    location.assign(`${this.config.manager_origin}/oauth/${encodeURIComponent(user)}?${params}`);
  }
  async complete(){
    const query=new URLSearchParams(location.search);
    if(query.has('error')){history.replaceState(null,'',this.path);throw Error(`Authorization: ${query.get('error')}`);}
    if(query.has('code')){
      const state=this.get('state'),verifier=this.get('verifier');sessionStorage.removeItem(`${this.prefix}_state`);sessionStorage.removeItem(`${this.prefix}_verifier`);history.replaceState(null,'',this.path);
      if(!state||query.get('state')!==state||!verifier)throw Error('Authorization state did not match. Connect again.');
      const response=await fetch(`${this.config.storage_origin}/oauth/token`,{method:'POST',credentials:'omit',headers:{'Content-Type':'application/x-www-form-urlencoded'},body:new URLSearchParams({grant_type:'authorization_code',code:query.get('code'),client_id:location.origin,redirect_uri:`${location.origin}${this.path}`,code_verifier:verifier})});
      if(!response.ok)throw Error('Could not authorize the app. Connect again.');this.set('token',(await response.json()).access_token);
    }return !!this.get('token');
  }
}

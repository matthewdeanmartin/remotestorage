import { test,expect } from '@playwright/test';
import { startServer,password } from '../../scripts/harness.mjs';
test.setTimeout(60_000);
let server;
test.beforeEach(async()=>{server=await startServer();});
test.afterEach(async()=>{await server?.stop();});

test('mini apps cannot use owner cookies or manager APIs, even with CSP disabled',async({browser})=>{
  const context=await browser.newContext({bypassCSP:true});
  try{
    const owner=await context.newPage();await owner.goto(`${server.base}/login`);
    await owner.getByLabel('Username',{exact:true}).fill('alice');await owner.getByLabel('Password',{exact:true}).fill(password);await owner.getByRole('button',{name:'Sign in',exact:true}).click();await owner.waitForURL(`${server.base}/account`);
    const me=await(await owner.request.get(`${server.base}/manage/me`)).json();
    const cookie=(await context.cookies(server.base)).find(c=>c.name==='rs_session');expect(cookie.httpOnly).toBe(true);
    const note=await context.newPage();await note.goto(`${server.notesBase}/demo`);await note.getByLabel('Household username').fill('alice');await note.getByRole('button',{name:'Connect storage',exact:true}).click();await expect(note.getByRole('heading',{name:'Allow app access?'})).toBeVisible();await note.getByRole('button',{name:'Allow access',exact:true}).click();await expect(note.getByRole('status')).toContainText('No note yet');
    await note.getByLabel('Your note').fill('Only notes-authorized apps may read this');await note.getByRole('button',{name:'Save note',exact:true}).click();await expect(note.getByRole('status')).toContainText('Saved.');
    const author=await context.newPage();await author.goto(`${server.authorBase}/author`);await author.getByLabel('Household username').fill('alice');await author.getByRole('button',{name:'Connect storage',exact:true}).click();await expect(author.getByRole('heading',{name:'Allow app access?'})).toBeVisible();await author.getByRole('button',{name:'Allow access',exact:true}).click();await expect(author.getByRole('status')).toContainText('No page saved');
    expect((await context.cookies(server.authorBase)).some(c=>c.name==='rs_session')).toBe(false);expect((await context.cookies(server.notesBase)).some(c=>c.name==='rs_session')).toBe(false);
    const seen=[];author.on('request',r=>{if(r.url().startsWith(`${server.base}/manage/`))seen.push(r.url());});
    const attack=await author.evaluate(async({manager,storage,csrf})=>{
      const attempts=[];
      for(const path of ['/manage/me','/manage/summary','/manage/document?path=notes/demo.txt']){try{const r=await fetch(`${manager}${path}`,{credentials:'include'});attempts.push({readable:true,status:r.status});}catch{attempts.push({readable:false});}}
      let changed=false;try{const r=await fetch(`${manager}/manage/password`,{method:'POST',credentials:'include',headers:{'Content-Type':'application/json','X-CSRF-Token':csrf},body:JSON.stringify({password:'hacked'})});changed=r.ok;}catch{}
      const token=sessionStorage.getItem('author_token');
      const denied=await fetch(`${storage}/storage/alice/notes/demo.txt`,{headers:{Authorization:`Bearer ${token}`},credentials:'omit'});
      return {attempts,changed,scopeStatus:denied.status,notesToken:sessionStorage.getItem('rs_token'),cookie:document.cookie};
    },{manager:server.base,storage:server.storageBase,csrf:me.csrf});
    expect(attack.attempts.every(a=>!a.readable)).toBe(true);expect(seen.length).toBeGreaterThanOrEqual(3);expect(attack.changed).toBe(false);expect(attack.scopeStatus).toBe(403);expect(attack.notesToken).toBeNull();expect(attack.cookie).not.toContain('rs_session');
    const data=await owner.request.get(`${server.base}/manage/document?path=notes/demo.txt`);expect(await data.text()).toBe('Only notes-authorized apps may read this');
    const cookieHeader={Cookie:`rs_session=${cookie.value}`};
    for(const origin of [server.storageBase,server.notesBase,server.authorBase,server.legacyBase,server.publishBase]) {
      expect((await owner.request.get(`${origin}/manage/me`,{headers:cookieHeader})).status()).toBe(404);
    }
    const direct=await owner.request.post(`${server.base}/manage/password`,{headers:{...cookieHeader,Origin:server.authorBase,'X-CSRF-Token':me.csrf},data:{password:'hacked'}});expect(direct.status()).toBe(403);
    expect((await owner.request.get(`${server.base}/demo.js`)).status()).toBe(404);expect((await owner.request.get(`${server.base}/storage/alice/notes/demo.txt`)).status()).toBe(404);
  }finally{await context.close();}
});

test('each deployed origin exposes only its intended endpoints',async({request})=>{
  for(const origin of [server.notesBase,server.authorBase]) {
    expect((await request.get(`${origin}/manage/status`)).status()).toBe(404);
    expect((await request.post(`${origin}/manage/setup`,{data:{username:'bad',password:'1234'}})).status()).toBe(405);
    expect((await request.get(`${origin}/storage/alice/notes/test`)).status()).toBe(404);
  }
  expect((await request.get(`${server.notesBase}/author.js`)).status()).toBe(404);expect((await request.get(`${server.authorBase}/demo.js`)).status()).toBe(404);
  const rejected=await request.get(`${server.base}/manage/status`,{headers:{Origin:server.notesBase}});expect(rejected.status()).toBe(403);expect(rejected.headers()['access-control-allow-origin']).toBeUndefined();
  const old=await request.get(`${server.legacyBase}/`,{maxRedirects:0});expect(old.status()).toBe(303);expect(old.headers().location).toBe(`${server.base}/`);
  const config=await(await request.get(`${server.authorBase}/config.json`)).json();expect(config.manager_origin).toBe(server.base);expect(config.storage_origin).toBe(server.storageBase);
});

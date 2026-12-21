import { test, expect } from '@playwright/test';
import { startServer } from '../../scripts/harness.mjs';
test.setTimeout(60_000);

let server;
test.beforeEach(async () => { server=await startServer({seedUsers:[]}); });
test.afterEach(async () => { await server?.stop(); });

async function setup(page) {
  await page.goto(server.base);
  await expect(page.getByRole('heading',{name:'Create your administrator'})).toBeVisible();
  await page.getByLabel('Username',{exact:true}).fill('admin');
  await page.getByLabel('Password',{exact:true}).fill('abc');
  await expect(page.getByRole('button',{name:'Create administrator'})).toBeDisabled();
  await page.getByLabel('Password',{exact:true}).fill('abcd');
  await page.getByRole('button',{name:'Create administrator'}).click();
  await expect(page.getByRole('heading',{name:'Launch your apps'})).toBeVisible();
  await page.getByRole('button',{name:'Documents',exact:true}).click();
}
async function login(page,name,pass) {
  await page.goto(server.base);
  await page.getByLabel('Username',{exact:true}).fill(name);
  await page.getByLabel('Password',{exact:true}).fill(pass);
  await page.getByRole('button',{name:'Sign in',exact:true}).click();
  await expect(page.getByRole('heading',{name:'Launch your apps'})).toBeVisible();
  await page.getByRole('button',{name:'Documents',exact:true}).click();
}

test('first-run Angular setup, user isolation, admin documents, password reset and account deletion',async({page,browser})=>{
  const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await setup(page);
  await page.getByRole('button',{name:'Household accounts',exact:true}).click();
  await page.getByLabel('New username',{exact:true}).fill('bob');
  await page.getByLabel('Initial password',{exact:true}).fill('1234');
  await page.getByRole('button',{name:'Create account',exact:true}).click();
  await expect(page.getByRole('status')).toContainText('Account bob created');
  await page.getByRole('button',{name:'Manage bob',exact:true}).click();
  await page.getByRole('button',{name:'Documents',exact:true}).click();
  await page.getByRole('button',{name:'+ New document',exact:true}).click();
  await page.getByLabel('Document path',{exact:true}).fill('notes/admin-created.txt');
  await page.getByLabel('Document content',{exact:true}).fill('A note in Bob’s own storage');
  await page.getByRole('button',{name:'Save document',exact:true}).click();
  await expect(page.getByRole('status')).toContainText('Document saved');
  const memberContext=await browser.newContext();const member=await memberContext.newPage();
  try {
    await login(member,'bob','1234');
    await expect(member.getByRole('button',{name:'notes/admin-created.txt',exact:true})).toBeVisible();
    await expect(member.getByRole('button',{name:'Household accounts',exact:true})).toHaveCount(0);
    const denied=await member.evaluate(async()=>{
      const me=await(await fetch('/manage/me')).json();
      const headers={'Content-Type':'application/json','X-CSRF-Token':me.csrf};
      return await Promise.all([
        fetch('/manage/metrics').then(r=>r.status),fetch('/manage/history?user=admin').then(r=>r.status),fetch('/manage/users').then(r=>r.status),fetch('/manage/summary?user=admin').then(r=>r.status),
        fetch('/manage/password?user=admin',{method:'POST',headers,body:JSON.stringify({password:'hacked'})}).then(r=>r.status),
        fetch('/manage/user?user=bob',{method:'POST',headers,body:JSON.stringify({admin:true})}).then(r=>r.status),
        fetch('/manage/document?user=admin&path=notes/test.txt').then(r=>r.status)
      ]);
    });expect(denied).toEqual([403,403,403,403,403,403,403]);
    await member.getByRole('button',{name:'notes/admin-created.txt',exact:true}).click();
    await expect(member.getByLabel('Document content',{exact:true})).toHaveValue('A note in Bob’s own storage');
    await member.getByLabel('Document content',{exact:true}).fill('Updated by Bob');
    await member.getByRole('button',{name:'Save document',exact:true}).click();
    await expect(member.getByRole('status')).toContainText('Document saved');
    await page.getByRole('button',{name:'Account & security',exact:true}).click();
    await page.getByLabel('New password',{exact:true}).fill('5555');
    await page.getByRole('button',{name:'Reset password',exact:true}).click();
    await expect(page.getByRole('status')).toContainText('Password reset');
    await member.reload();await expect(member.getByRole('heading',{name:'Sign in to your storage'})).toBeVisible();
    await login(member,'bob','5555');
    await page.getByRole('button',{name:'Household accounts',exact:true}).click();
    await page.getByLabel('Type bob to confirm').fill('bob');
    await page.getByRole('button',{name:'Delete account',exact:true}).click();
    await expect(page.getByRole('status')).toContainText('Account and its documents deleted');
    await member.reload();await expect(member.getByRole('heading',{name:'Sign in to your storage'})).toBeVisible();
    await page.screenshot({path:'test-results/manager-admin.png',fullPage:true});
    expect(errors).toEqual([]);
  }finally{await memberContext.close();}
});

test('bootstrap is one-time, mutation guards hold and last administrator cannot be removed',async({page})=>{
  await page.goto(server.base);await expect(page.getByRole('heading',{name:'Create your administrator'})).toBeVisible();
  await page.screenshot({path:'test-results/manager-setup.png',fullPage:true});
  await setup(page);
  const results=await page.evaluate(async()=>{
    const me=await(await fetch('/manage/me')).json();const headers={'Content-Type':'application/json','X-CSRF-Token':me.csrf};
    return await Promise.all([
      fetch('/manage/setup',{method:'POST',headers,body:JSON.stringify({username:'intruder',password:'1234'})}).then(r=>r.status),
      fetch('/manage/user?user=admin',{method:'DELETE',headers}).then(r=>r.status),
      fetch('/manage/user?user=admin',{method:'POST',headers,body:JSON.stringify({admin:false})}).then(r=>r.status),
      fetch('/manage/users',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({username:'bad',password:'1234'})}).then(r=>r.status),
      fetch('/manage/users',{method:'POST',headers,body:JSON.stringify({username:'short',password:'123'})}).then(r=>r.status)
    ]);
  });expect(results).toEqual([409,409,409,403,400]);
  await page.setViewportSize({width:390,height:844});await page.screenshot({path:'test-results/manager-mobile.png',fullPage:true});
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true);
});

test('revision recovery enforces preconditions and supports deleted files and purge',async({page})=>{
  await setup(page);
  const result=await page.evaluate(async()=>{
    const me=await(await fetch('/manage/me')).json();
    const headers={'Content-Type':'text/plain','X-CSRF-Token':me.csrf};
    const url='/manage/document?path=notes/recovery.txt';
    const first=await fetch(url,{method:'PUT',headers:{...headers,'If-None-Match':'*'},body:'original'});
    const second=await fetch(url,{method:'PUT',headers:{...headers,'If-Match':first.headers.get('ETag')},body:'updated'});
    const history=await(await fetch('/manage/history')).json();
    const revision=history.revisions[0];
    const restore=(version)=>fetch('/manage/restore',{method:'POST',headers:{...headers,'Content-Type':'application/json'},body:JSON.stringify({...revision,current_version:version})});
    const stale=(await restore('stale')).status;
    const csrf=(await fetch('/manage/restore',{method:'POST',headers:{'Content-Type':'application/json'},body:'{}'})).status;
    const removed=(await fetch(url,{method:'DELETE',headers:{...headers,'If-Match':second.headers.get('ETag')}})).status;
    const restored=(await restore('')).status;
    const read=await fetch(url);
    const body=await read.text();
    return {stale,csrf,removed,restored,body,etag:read.headers.get('ETag'),original:first.headers.get('ETag')};
  });
  expect(result).toMatchObject({stale:412,csrf:403,removed:200,restored:200,body:'original'});
  expect(result.etag).not.toBe(result.original);
  await page.reload();
  await page.getByRole('button',{name:'Documents',exact:true}).click();
  await expect(page.getByRole('heading',{name:'Version history and recovery'})).toBeVisible();
  await expect(page.getByRole('button',{name:'Restore revision',exact:true})).toHaveCount(2);
  page.once('dialog', dialog=>dialog.accept());
  await page.getByRole('button',{name:'Discard all history'}).click();
  await expect(page.getByRole('status')).toContainText('History discarded');
  await expect(page.getByRole('button',{name:'Restore revision',exact:true})).toHaveCount(0);
});

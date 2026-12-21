import { test, expect } from '@playwright/test';
import { startServer, password } from '../../scripts/harness.mjs';
test.setTimeout(60_000);
let server;
test.beforeEach(async()=>{server=await startServer();});
test.afterEach(async()=>{await server?.stop();});

async function login(page) {
  // The fixture contains ordinary alice/bob users; initialize the real role model separately.
  await page.goto(server.base);
  await page.request.post(`${server.base}/manage/setup`,{headers:{Origin:server.base},data:{username:'admin',password:'1234'}});
  await page.reload(); // fixture setup cookie belongs to page's request context
  if(await page.getByRole('heading',{name:'Sign in to your storage'}).isVisible()) {
    await page.getByLabel('Username',{exact:true}).fill('alice');await page.getByLabel('Password',{exact:true}).fill(password);await page.getByRole('button',{name:'Sign in',exact:true}).click();
  } else {
    await page.getByRole('button',{name:'Sign out',exact:true}).click();
    await page.getByLabel('Username',{exact:true}).fill('alice');await page.getByLabel('Password',{exact:true}).fill(password);await page.getByRole('button',{name:'Sign in',exact:true}).click();
  }
  await expect(page.getByRole('heading',{name:'Launch your apps'})).toBeVisible();
}

test('save, edit, launch and remove app shortcuts; confirm a suggested account before authorization',async({page})=>{
  await login(page);
  await page.getByRole('button',{name:'+ Add app',exact:true}).click();
  await page.getByLabel('App name',{exact:true}).fill('My notebook');await page.getByLabel('App URL',{exact:true}).fill(`${server.notesBase}/demo`);await page.getByRole('button',{name:'Save app',exact:true}).click();
  await expect(page.getByRole('status')).toContainText('App saved');await page.reload();
  const launch=page.getByRole('link',{name:'Open My notebook ↗',exact:true});await expect(launch).toBeVisible();
  const href=await launch.getAttribute('href');expect(new URLSearchParams(new URL(href).hash.slice(1)).get('remotestorage')).toBe(`alice@${new URL(server.base).host}`);expect(href).not.toContain('access_token');
  const before=await page.evaluate(async()=>{const me=await(await fetch('/manage/summary')).json();return me.grants.length;});
  const popup=page.waitForEvent('popup');await launch.click();const demo=await popup;
  await expect(demo.getByRole('heading',{name:'Connect the suggested storage?'})).toBeVisible();await expect(demo.getByRole('button',{name:'Load latest',exact:true})).toBeDisabled();
  expect(await demo.evaluate(()=>sessionStorage.getItem('rs_token'))).toBeNull();
  await demo.getByRole('button',{name:'Continue with this storage',exact:true}).click();await expect(demo.getByRole('heading',{name:'Allow app access?'})).toBeVisible();await demo.getByRole('button',{name:'Allow access',exact:true}).click();await expect(demo.getByRole('status')).toContainText('No note yet');
  await demo.close();
  const after=await page.evaluate(async()=>{const me=await(await fetch('/manage/summary')).json();return me.grants.length;});expect(after).toBe(before+1);
  await page.getByRole('button',{name:'Edit shortcut',exact:true}).click();await page.getByLabel('App name',{exact:true}).fill('Renamed notebook');await page.getByRole('button',{name:'Save app',exact:true}).click();await expect(page.getByRole('link',{name:'Open Renamed notebook ↗',exact:true})).toBeVisible();
  await page.screenshot({path:'test-results/app-launcher.png',fullPage:true});
  await page.getByRole('button',{name:'Remove shortcut',exact:true}).click();await expect(page.getByRole('status')).toContainText('storage permissions are unchanged');await expect(page.getByRole('link',{name:'Open Renamed notebook ↗',exact:true})).toHaveCount(0);
  const still=await page.evaluate(async()=>{const s=await(await fetch('/manage/summary')).json();return s.grants.length;});expect(still).toBe(after);
});

test('author a page through the storage API and view its public website on a separate origin',async({page,browser})=>{
  await login(page);
  const popup=page.waitForEvent('popup');await page.getByRole('link',{name:'Open One-page website ↗',exact:true}).click();const author=await popup;
  await expect(author.getByRole('heading',{name:'Connect the suggested storage?'})).toBeVisible();await author.getByRole('button',{name:'Continue with this storage',exact:true}).click();await expect(author.getByRole('heading',{name:'Allow app access?'})).toBeVisible();await expect(author.locator('code')).toContainText('www:rw');await author.getByRole('button',{name:'Allow access',exact:true}).click();await expect(author.getByRole('status')).toContainText('No page saved');
  const html='<!doctype html><html><meta charset="utf-8"><title>Alice’s page</title><style>body{font:24px system-ui;margin:40px;color:#294638}</style><h1>A tiny site from my storage</h1><script>document.body.dataset.published="yes"</script></html>';
  const privateWrite=await page.evaluate(async()=>{const me=await(await fetch('/manage/me')).json();return(await fetch('/manage/document?path=notes/private.txt',{method:'PUT',headers:{'Content-Type':'text/plain','X-CSRF-Token':me.csrf,'If-None-Match':'*'},body:'private household data'})).status;});expect(privateWrite).toBe(200);
  await author.getByLabel('Your page',{exact:true}).fill(html);await author.getByRole('button',{name:'Update preview',exact:true}).click();await expect(author.frameLocator('iframe').getByRole('heading',{name:'A tiny site from my storage'})).toBeVisible();
  await author.getByRole('button',{name:'Save & publish',exact:true}).click();await expect(author.getByRole('status')).toContainText('published');const published=await author.getByRole('link',{name:'Open published page ↗',exact:true}).getAttribute('href');expect(new URL(published).origin).toBe(server.publishBase);expect(new URL(published).origin).not.toBe(server.base);
  const anonymous=await browser.newContext();try{
    const website=await anonymous.newPage();await website.goto(published);await expect(website.getByRole('heading',{name:'A tiny site from my storage'})).toBeVisible();expect(await website.locator('body').getAttribute('data-published')).toBe('yes');
    const privatePath=await website.request.get(`${server.publishBase}/alice/notes/private.txt`);expect(privatePath.status()).toBe(404);
    const blocked=await website.evaluate(async base=>{try{await fetch(`${base}/manage/me`,{credentials:'include'});return false;}catch{return true;}},server.base);expect(blocked).toBe(true);
  }finally{await anonymous.close();}
  await author.screenshot({path:'test-results/author-mini-app.png',fullPage:true});
  await author.reload();await expect(author.getByRole('status')).toContainText('Loaded your saved page');await expect(author.getByLabel('Your page',{exact:true})).toHaveValue(html);
  const updated=await author.evaluate(async storage=>{const t=sessionStorage.getItem('author_token');return(await fetch(`${storage}/storage/alice/public/www/default/index.html`,{method:'PUT',headers:{Authorization:`Bearer ${t}`,'Content-Type':'text/html'},body:'<h1>Changed in another app</h1>'})).status;},server.storageBase);expect(updated).toBe(200);
  await author.getByRole('button',{name:'Save & publish',exact:true}).click();await expect(author.getByRole('status')).toContainText('Another app changed this page');
  // A write outside this app's www scope is refused by the normal storage API.
  const wrongScope=await author.evaluate(async storage=>{const t=sessionStorage.getItem('author_token');return(await fetch(`${storage}/storage/alice/notes/cannot-write`,{method:'PUT',headers:{Authorization:`Bearer ${t}`,'Content-Type':'text/plain'},body:'no'})).status;},server.storageBase);expect(wrongScope).toBe(403);
  await author.close();
});

test('storage hints override accompanying tokens or codes and may be declined',async({page})=>{
  const account=`alice@${new URL(server.base).host}`;
  await page.goto(`${server.notesBase}/demo?code=untrusted#${new URLSearchParams({remotestorage:account,access_token:'untrusted',state:'untrusted'})}`);
  await expect(page.getByRole('heading',{name:'Connect the suggested storage?'})).toBeVisible();expect(await page.evaluate(()=>sessionStorage.getItem('rs_token'))).toBeNull();await page.getByRole('button',{name:'Cancel launch',exact:true}).click();await expect(page.getByRole('status')).toContainText('Launch cancelled');
  await page.goto(`${server.authorBase}/author?code=untrusted#${new URLSearchParams({remotestorage:account,access_token:'untrusted'})}`);await expect(page.getByRole('heading',{name:'Connect the suggested storage?'})).toBeVisible();expect(await page.evaluate(()=>sessionStorage.getItem('author_token'))).toBeNull();await page.getByRole('button',{name:'Cancel launch',exact:true}).click();await expect(page.getByRole('status')).toContainText('No storage permissions were granted');
});

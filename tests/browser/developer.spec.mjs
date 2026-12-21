import { test, expect } from '@playwright/test';
import { createServer } from 'node:http';
import { readFileSync } from 'node:fs';
import { startServer } from '../../scripts/harness.mjs';
test.setTimeout(90_000);

let server;
test.beforeEach(async () => { server = await startServer({ seedUsers: [] }); });
test.afterEach(async () => { await server?.stop(); });

async function setup(page) {
  await page.goto(server.base);
  await page.getByLabel('Username', { exact: true }).fill('admin');
  await page.getByLabel('Password', { exact: true }).fill('abcd');
  await page.getByRole('button', { name: 'Create administrator' }).click();
  await expect(page.getByRole('heading', { name: 'Launch your apps' })).toBeVisible();
}

/** Serves one HTML file on a loopback origin, like a small board would. */
async function host(html) {
  const web = createServer((req, res) => { res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }); res.end(html); });
  await new Promise(resolve => web.listen(0, '127.0.0.1', resolve));
  return { url: `http://127.0.0.1:${web.address().port}/`, close: () => new Promise(r => web.close(r)) };
}

test('the generated starter app connects, adds, edits, handles conflicts and deletes', async ({ page, context }) => {
  await setup(page);
  await page.getByRole('button', { name: 'Developer', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Build an app' })).toBeVisible();
  await expect(page.getByLabel('Brief preview')).toHaveValue(/admin@127\.0\.0\.10/);
  await expect(page.getByLabel('Brief preview')).toHaveValue(/chores:rw/);
  const download = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Download app (index.html)' }).click();
  const file = await download;
  expect(file.suggestedFilename()).toBe('index.html');
  const html = readFileSync(await file.path(), 'utf-8');
  expect(html).toContain(`${server.storageBase}/storage/admin`);

  const web = await host(html);
  try {
    const app = await context.newPage();
    const errors = []; app.on('pageerror', e => errors.push(e.message));
    await app.goto(web.url);
    await app.getByRole('button', { name: 'Connect household storage' }).click();
    await expect(app.getByRole('heading', { name: 'Allow app access?' })).toBeVisible();
    await expect(app.locator('code')).toContainText('chores:rw');
    await app.getByRole('button', { name: 'Allow access', exact: true }).click();
    await expect(app.getByRole('status')).toContainText('Nothing here yet');
    await app.getByPlaceholder('Something to remember').fill('Water the plants');
    await app.getByRole('button', { name: 'Add', exact: true }).click();
    await expect(app.getByRole('listitem')).toContainText('Water the plants');
    app.once('dialog', d => d.accept('Water the plants twice'));
    await app.getByRole('button', { name: 'Edit', exact: true }).click();
    await expect(app.getByRole('listitem')).toContainText('Water the plants twice');

    // Another device edits first: the app's stale write gets a 412 and reloads.
    const token = await app.evaluate(() => sessionStorage.getItem('rs:chores'));
    const root = `${server.storageBase}/storage/admin/chores/items/`;
    const listing = await (await fetch(root, { headers: { Authorization: `Bearer ${token}` } })).json();
    const name = Object.keys(listing.items)[0];
    const current = await fetch(root + name, { headers: { Authorization: `Bearer ${token}` } });
    await fetch(root + name, { method: 'PUT', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json', 'If-Match': current.headers.get('ETag') }, body: JSON.stringify({ text: 'Changed on the phone' }) });
    app.once('dialog', d => d.accept('Stale edit'));
    await app.getByRole('button', { name: 'Edit', exact: true }).click();
    await expect(app.getByRole('status')).toContainText('Changed elsewhere first');
    await expect(app.getByRole('listitem')).toContainText('Changed on the phone');

    // The app shows up under Connected apps with what it stores.
    await page.getByRole('button', { name: 'Connected apps', exact: true }).click();
    const card = page.locator('.app-card', { hasText: web.url.replace(/\/$/, '') });
    await expect(card).toContainText('1 documents');
    await card.getByRole('button', { name: 'Make read-only' }).click();
    await expect(page.getByRole('status')).toContainText('can now only read');
    await app.getByPlaceholder('Something to remember').fill('Blocked');
    await app.getByRole('button', { name: 'Add', exact: true }).click();
    await expect(app.getByRole('status')).toContainText('Add failed (403)');
    // The app clears and refetches its list after every action; once the item
    // is back, that reload is done and cannot race the revocation below.
    await expect(app.getByRole('listitem')).toHaveCount(1);

    page.once('dialog', d => d.accept());
    await card.getByRole('button', { name: 'Revoke and delete its data' }).click();
    await expect(page.getByRole('status')).toContainText('revoked and its data deleted');
    await expect(page.getByRole('heading', { name: 'No connected apps' })).toBeVisible();
    await app.reload();
    // Crosses the manager, storage and app servers: allow a slow machine time.
    await expect(app.getByRole('status')).toContainText('Access expired or was revoked', { timeout: 15_000 });
    expect(errors).toEqual([]);
  } finally { await web.close(); }
});

test('developer tokens and the API explorer exercise the protocol, conflicts included', async ({ page }) => {
  await setup(page);
  await page.getByRole('button', { name: 'Developer', exact: true }).click();
  await page.getByLabel('Label').fill('explorer test');
  await page.getByLabel('Scope').fill('chores:rw');
  await page.getByRole('button', { name: 'Create token', exact: true }).click();
  await expect(page.getByRole('status', { name: 'New token' })).toContainText('not shown again');

  await page.getByLabel('Method').selectOption('PUT');
  await page.getByLabel('Path').fill('chores/items/one');
  await page.getByLabel('If-None-Match').fill('*');
  await page.locator('textarea[name="body"]').fill('{"text":"one"}');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByLabel('Response', { exact: true })).toContainText('201');

  await page.getByLabel('Method').selectOption('GET');
  await page.getByLabel('If-None-Match').fill('');
  await page.getByLabel('Path').fill('chores/items/');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByLabel('Response', { exact: true })).toContainText('application/ld+json');
  await page.getByRole('button', { name: 'one', exact: true }).click();
  await expect(page.getByLabel('Response body')).toHaveValue(/"text": "one"/);

  await page.getByLabel('Method').selectOption('PUT');
  await page.getByLabel('If-Match').fill('"stale"');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByLabel('Response', { exact: true })).toContainText('412');

  await page.getByRole('button', { name: 'Connected apps', exact: true }).click();
  await expect(page.locator('.app-card')).toContainText('developer token');
  await expect(page.locator('.app-card')).toContainText('last used');
});

test('account export downloads a zip of every document', async ({ page }) => {
  await setup(page);
  await page.evaluate(async () => {
    const me = await (await fetch('/manage/me')).json();
    await fetch('/manage/document?path=notes/a.txt', { method: 'PUT', headers: { 'Content-Type': 'text/plain', 'X-CSRF-Token': me.csrf, 'If-None-Match': '*' }, body: 'hello' });
  });
  await page.getByRole('button', { name: 'Account & security', exact: true }).click();
  const download = page.waitForEvent('download');
  await page.getByRole('link', { name: 'Download all documents (.zip)' }).click();
  const file = await download;
  expect(file.suggestedFilename()).toBe('admin-storage.zip');
  const bytes = readFileSync(await file.path());
  expect(bytes.subarray(0, 2).toString()).toBe('PK');
  expect(bytes.includes(Buffer.from('documents/notes/a.txt'))).toBe(true);
});

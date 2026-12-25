import { test, expect } from '@playwright/test';
import { startServer, password } from '../../scripts/harness.mjs';
import { grant } from '../../scripts/harness.mjs';
import { createServer } from 'node:http';
import { once } from 'node:events';

let server;
test.beforeAll(async () => { server = await startServer(); });
test.afterAll(async () => { await server?.stop(); });

async function connect(page) {
  await page.goto(`${server.notesBase}/demo`);
  await page.getByLabel('Household username').fill('alice');
  await page.getByRole('button', { name: 'Connect storage' }).click();
  await page.getByLabel('Username', { exact: true }).fill('alice');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Allow app access?' })).toBeVisible();
  await page.getByRole('button', { name: 'Allow access' }).click();
  await expect(page).toHaveURL(`${server.notesBase}/demo`);
  await expect(page.getByRole('status')).toContainText(/No note yet|Loaded latest/);
}

test('two independent browsers sync and detect concurrent edits; revoke denies access', async ({ browser }) => {
  const a = await browser.newContext(); const b = await browser.newContext();
  const first = await a.newPage(); const second = await b.newPage();
  const errors = [];
  first.on('pageerror', (e) => errors.push(e.message)); second.on('pageerror', (e) => errors.push(e.message));
  try {
    await connect(first); await connect(second);
    await first.getByLabel('Your note').fill('A shared household note 🌍');
    await first.getByRole('button', { name: 'Save note' }).click();
    await expect(first.getByRole('status')).toContainText('Saved.');
    await second.getByRole('button', { name: 'Load latest' }).click();
    await expect(second.getByLabel('Your note')).toHaveValue('A shared household note 🌍');
    await second.screenshot({ path: 'test-results/household-demo.png', fullPage: true });
    await first.getByLabel('Your note').fill('A newer edit');
    // The status still says "Saved." from the first save: wait for the reply.
    const saved = first.waitForResponse((r) => r.request().method() === 'PUT');
    await first.getByRole('button', { name: 'Save note' }).click();
    expect((await saved).ok()).toBe(true);
    await second.getByLabel('Your note').fill('Stale edit');
    await second.getByRole('button', { name: 'Save note' }).click();
    await expect(second.getByRole('status')).toContainText('Another device changed');
    await second.getByRole('button', { name: 'Load latest' }).click();
    await expect(second.getByLabel('Your note')).toHaveValue('A newer edit');
    await first.goto(`${server.base}/account`);
    await expect(first.getByRole('heading', { name: 'Your household storage' })).toBeVisible();
    const buttons = first.getByRole('button', { name: 'Revoke', exact: true });
    while (await buttons.count()) await buttons.first().click();
    await second.getByRole('button', { name: 'Load latest' }).click();
    await expect(second.getByRole('status')).toContainText('401');
    expect(errors).toEqual([]);
  } finally { await a.close(); await b.close(); }
});

test('an app on a different origin can preflight, write, read ETags and see auth failures', async ({ page }) => {
  const app = createServer((_req, res) => { res.setHeader('Content-Type', 'text/html'); res.end('<!doctype html><title>Independent app</title><h1>Independent app origin</h1>'); });
  app.listen(0, '127.0.0.1'); await once(app, 'listening');
  try {
    const token = await grant(server.base);
    await page.goto(`http://127.0.0.1:${app.address().port}`);
    const result = await page.evaluate(async ({ base, token }) => {
      const path = `${base}/storage/alice/notes/cross-origin.txt`;
      const put = await fetch(path, { method: 'PUT', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'text/plain', 'If-None-Match': '*' }, body: 'from a separate app origin' });
      const read = await fetch(path, { headers: { Authorization: `Bearer ${token}` } });
      const denied = await fetch(path);
      return { put: put.status, tag: put.headers.get('ETag'), read: read.status, body: await read.text(), denied: denied.status, error: await denied.json() };
    }, { base: server.storageBase, token });
    expect(result.put).toBe(201); expect(result.tag).toBeTruthy(); expect(result.read).toBe(200); expect(result.body).toBe('from a separate app origin'); expect(result.denied).toBe(401); expect(result.error.error).toContain('bearer token');
  } finally { await new Promise((resolve) => app.close(resolve)); }
});

test('consent denial returns a visible error and no token', async ({ page }) => {
  await page.goto(`${server.notesBase}/demo`);
  await page.getByLabel('Household username').fill('alice');
  await page.getByRole('button', { name: 'Connect storage' }).click();
  await page.getByLabel('Username', { exact: true }).fill('alice');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Deny', exact: true }).click();
  await expect(page.getByRole('status')).toContainText('access_denied');
  expect(await page.evaluate(() => sessionStorage.getItem('rs_token'))).toBeNull();
});

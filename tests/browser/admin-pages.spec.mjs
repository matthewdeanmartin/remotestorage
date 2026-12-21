import { test, expect } from '@playwright/test';
import { startServer } from '../../scripts/harness.mjs';
test.setTimeout(60_000);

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

test('server health shows capacity against every limit and per-account use', async ({ page }) => {
  const errors = []; page.on('pageerror', e => errors.push(e.message));
  await setup(page);
  await page.getByRole('button', { name: 'Server health', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Storage capacity' })).toBeVisible();
  await expect(page.getByRole('meter', { name: 'Accounts' })).toHaveAttribute('aria-valuenow', '2');
  await expect(page.getByRole('meter', { name: 'Flash for documents' })).toBeVisible();
  await expect(page.getByRole('cell', { name: 'admin', exact: true })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Server', exact: true })).toBeVisible();
  // The address survives a reload (hash route).
  await page.reload();
  await expect(page.getByRole('heading', { name: 'Server health' })).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await page.screenshot({ path: 'test-results/manager-health.png', fullPage: true });
  expect(errors).toEqual([]);
});

test('household settings change the name and allowed HTTP apps, and refuse bad input', async ({ page }) => {
  await setup(page);
  await page.getByRole('button', { name: 'Household settings', exact: true }).click();
  await page.getByLabel('Household name').fill('Martins');
  await page.getByLabel('Use my own list').check();
  await page.getByLabel('Allowed origins, one per line').fill('http://*.local\nhttp://192.168.1.50:8080');
  await page.getByLabel('Quota for new accounts (MiB)').fill('2');
  await page.getByRole('button', { name: 'Save settings', exact: true }).click();
  await expect(page.getByRole('status')).toContainText('Settings saved');
  await expect(page.locator('.brand')).toContainText('Martins');
  await page.reload();
  await expect(page.locator('.brand')).toContainText('Martins');
  await expect(page.getByLabel('Allowed origins, one per line')).toHaveValue('http://*.local\nhttp://192.168.1.50:8080');
  // New accounts get the household default quota.
  await page.getByRole('button', { name: 'Household accounts', exact: true }).click();
  await page.getByLabel('New username', { exact: true }).fill('kid');
  await page.getByLabel('Initial password', { exact: true }).fill('1234');
  await page.getByRole('button', { name: 'Create account', exact: true }).click();
  await expect(page.getByRole('row', { name: /kid/ })).toContainText('2.0 MiB');
  // A household HTTP app is now allowed to ask for access.
  const consent = await page.evaluate(async () => (await fetch('/oauth/admin?' + new URLSearchParams({ redirect_uri: 'http://chores.local/', response_type: 'token', scope: 'chores:rw' }))).status);
  expect(consent).toBe(200);
  await page.getByRole('button', { name: 'Household settings', exact: true }).click();
  await page.getByLabel('Allowed origins, one per line').fill('http://*');
  await page.getByRole('button', { name: 'Save settings', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('not http://*.name');
});

test('a page that fails to download offers a retry instead of a blank screen', async ({ page }) => {
  await setup(page);
  await page.route(/\/ui\/chunk-.*\.js$/, route => route.abort());
  await page.evaluate(() => { location.hash = '/settings'; });
  await expect(page.getByRole('heading', { name: 'This page did not load' })).toBeVisible();
  await page.unroute(/\/ui\/chunk-.*\.js$/);
  await page.getByRole('button', { name: 'Try again', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Household', exact: true })).toBeVisible();
});

test('members do not see administration pages, even by address', async ({ page, browser }) => {
  await setup(page);
  await page.getByRole('button', { name: 'Household accounts', exact: true }).click();
  await page.getByLabel('New username', { exact: true }).fill('bob');
  await page.getByLabel('Initial password', { exact: true }).fill('1234');
  await page.getByRole('button', { name: 'Create account', exact: true }).click();
  await expect(page.getByRole('status')).toContainText('Account bob created');
  const context = await browser.newContext(); const member = await context.newPage();
  try {
    await member.goto(`${server.base}/#/health`);
    await member.getByLabel('Username', { exact: true }).fill('bob');
    await member.getByLabel('Password', { exact: true }).fill('1234');
    await member.getByRole('button', { name: 'Sign in', exact: true }).click();
    await expect(member.getByRole('heading', { name: 'Launch your apps' })).toBeVisible();
    await expect(member.getByRole('button', { name: 'Server health' })).toHaveCount(0);
    const denied = await member.evaluate(async () => [(await fetch('/manage/capacity')).status, (await fetch('/manage/settings')).status]);
    expect(denied).toEqual([403, 403]);
  } finally { await context.close(); }
});

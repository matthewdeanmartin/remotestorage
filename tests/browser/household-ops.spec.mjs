import { test, expect } from '@playwright/test';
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

test('an invite link lets someone pick a password and join, once', async ({ page, browser }) => {
  await setup(page);
  await page.getByRole('button', { name: 'Household accounts', exact: true }).click();
  await page.getByLabel('Username (optional)').fill('kid');
  await page.getByRole('button', { name: 'Create invite link', exact: true }).click();
  const link = (await page.getByRole('status', { name: 'Invite link' }).locator('code').textContent()).trim();
  expect(link).toContain('#/join?invite=');
  await expect(page.getByRole('cell', { name: 'kid', exact: true })).toBeVisible();

  const context = await browser.newContext(); const guest = await context.newPage();
  try {
    await guest.goto(link);
    await expect(guest.getByRole('heading', { name: 'Join Household’s storage' })).toBeVisible();
    await expect(guest.getByLabel('Username')).toHaveValue('kid');
    await guest.getByLabel('Password').fill('4321');
    await guest.getByRole('button', { name: 'Join and sign in' }).click();
    await expect(guest.getByRole('heading', { name: 'Launch your apps' })).toBeVisible();
    await expect(guest.locator('.person')).toContainText('kid');
    expect(guest.url()).not.toContain('invite=');
    // Used once: the same link is now refused.
    const again = await browser.newContext(); const late = await again.newPage();
    await late.goto(link);
    await expect(late.getByRole('heading', { name: 'This invite cannot be used' })).toBeVisible();
    await again.close();
  } finally { await context.close(); }

  await page.getByRole('button', { name: 'Activity', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Household activity' })).toBeVisible();
  await expect(page.getByRole('row', { name: /joined with an invite/ })).toContainText('kid');
  await page.getByLabel('Filter activity').fill('invite');
  await expect(page.getByRole('row', { name: /set up the household/ })).toHaveCount(0);
});

test('trash shows deleted documents; restore and delete forever work', async ({ page }) => {
  await setup(page);
  await page.evaluate(async () => {
    const me = await (await fetch('/manage/me')).json();
    const h = { 'Content-Type': 'text/plain', 'X-CSRF-Token': me.csrf };
    for (const name of ['a', 'b']) {
      const put = await fetch(`/manage/document?path=notes/${name}.txt`, { method: 'PUT', headers: { ...h, 'If-None-Match': '*' }, body: name });
      await fetch(`/manage/document?path=notes/${name}.txt`, { method: 'DELETE', headers: { ...h, 'If-Match': put.headers.get('ETag') } });
    }
  });
  await page.getByRole('button', { name: 'Trash', exact: true }).click();
  await expect(page.getByRole('cell', { name: 'notes/a.txt', exact: true })).toBeVisible();
  await expect(page.getByRole('cell', { name: 'notes/b.txt', exact: true })).toBeVisible();
  await expect(page.getByText('20 versions per account, for 30 days')).toBeVisible();
  await page.getByRole('button', { name: 'Restore notes/a.txt' }).click();
  await expect(page.getByRole('status')).toContainText('notes/a.txt restored');
  await expect(page.getByRole('cell', { name: 'notes/a.txt', exact: true })).toHaveCount(0);
  page.once('dialog', d => d.accept());
  await page.getByRole('button', { name: 'Delete forever notes/b.txt' }).click();
  await expect(page.getByRole('heading', { name: 'Trash is empty' })).toBeVisible();
  await page.getByRole('button', { name: 'Documents', exact: true }).click();
  await expect(page.getByRole('button', { name: 'notes/a.txt', exact: true })).toBeVisible();
  // The restore is in the account's own activity.
  await page.getByRole('button', { name: 'Account & security', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Recent activity' })).toBeVisible();
  await expect(page.getByRole('row', { name: /restored a document/ })).toContainText('notes/a.txt');
});

test('connected apps show each app’s recent requests', async ({ page }) => {
  await setup(page);
  await page.getByRole('button', { name: 'Developer', exact: true }).click();
  await page.getByLabel('Label').fill('probe');
  await page.getByLabel('Scope').fill('chores:rw');
  await page.getByRole('button', { name: 'Create token', exact: true }).click();
  const token = (await page.getByRole('status', { name: 'New token' }).locator('code').textContent()).trim();
  const storage = `${server.storageBase}/storage/admin/chores/`;
  await page.evaluate(async ([url, t]) => {
    await fetch(url + 'x', { method: 'PUT', headers: { Authorization: `Bearer ${t}`, 'Content-Type': 'text/plain' }, body: 'x' });
    await fetch(url + 'missing', { headers: { Authorization: `Bearer ${t}` } });
  }, [storage, token]);
  await page.getByRole('button', { name: 'Connected apps', exact: true }).click();
  await page.getByText('Recent requests').click();
  await expect(page.getByRole('row', { name: /GET admin\/chores\/missing/ })).toContainText('404');
  await expect(page.getByRole('row', { name: /PUT admin\/chores\/x/ })).toContainText('201');
});

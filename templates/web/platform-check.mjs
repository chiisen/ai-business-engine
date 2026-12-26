import {chromium} from '@playwright/test'
import assert from 'node:assert/strict'

const endpoint = process.argv[2]
const existingDir = process.argv[3]
const browser = await chromium.launch({executablePath: process.env.CHROMIUM_PATH})
try {
  // Security checks on loopback server
  assert.equal((await fetch(endpoint + '/', {headers: {Origin: 'https://other.invalid'}})).status, 403)
  assert.equal((await fetch(endpoint + '/api/projects/create', {
    method: 'POST',
    headers: {'Content-Type': 'application/json'},
    body: JSON.stringify({name: 'evil'})
  })).status, 403)

  const page = await browser.newPage({viewport: {width: 360, height: 780}})
  page.setDefaultTimeout(5000)
  await page.goto(endpoint)

  // First launch empty state & navigation markers
  await page.locator('html[lang=zh-TW]').waitFor({state: 'attached'})
  await page.getByText('尚未開啟專案').waitFor()
  await page.getByText('尚未建立或開啟任何專案').waitFor()
  assert.equal(await page.locator('nav button').count(), 2)
  assert.equal(await page.locator('nav .upcoming[aria-disabled="true"]').count(), 6)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)

  // Keyboard navigation to settings and back home
  await page.getByRole('button', {name: '系統設定'}).focus()
  await page.keyboard.press('Enter')
  await page.getByRole('heading', {level: 1, name: '系統設定'}).waitFor()
  assert.equal(await page.evaluate(() => document.activeElement?.id), 'page-title')
  const langSaved = page.waitForResponse(r => r.url().endsWith('/api/preferences') && r.request().method() === 'POST')
  await page.getByLabel('語言').selectOption('en')
  assert.equal((await langSaved).status(), 204)
  await page.locator('html[lang=en]').waitFor({state: 'attached'})
  await page.getByRole('button', {name: 'Home'}).focus()
  await page.keyboard.press('Enter')
  await page.getByRole('heading', {level: 1, name: 'Home Dashboard'}).waitFor()
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)

  // Switch back to zh-TW and create a project
  await page.getByRole('button', {name: 'Settings'}).click()
  const langRestored = page.waitForResponse(r => r.url().endsWith('/api/preferences') && r.request().method() === 'POST')
  await page.getByLabel('Language').selectOption('zh-TW')
  assert.equal((await langRestored).status(), 204)
  await page.getByRole('button', {name: '首頁'}).click()
  await page.getByLabel('專案名稱').fill('shop-app')
  await page.getByRole('button', {name: '建立專案'}).click()
  await page.getByText('已建立並開啟專案：shop-app').waitFor()
  await page.getByText('目前專案：shop-app').first().waitFor()

  // Reload persists current and recent projects
  await page.reload()
  await page.getByText('目前專案：shop-app').first().waitFor()
  await page.getByRole('listitem').filter({hasText: 'shop-app'}).waitFor()

  // Open an existing standalone project directory
  await page.getByLabel('專案目錄路徑').fill(existingDir)
  await page.getByRole('button', {name: '開啟專案'}).click()
  await page.getByText('已開啟專案：payment-demo').waitFor()
  assert.equal(await page.getByRole('listitem').count(), 2)

  // Close current project returns indicator to empty while keeping recent list
  await page.getByRole('button', {name: '關閉目前專案'}).click()
  await page.getByText('尚未開啟專案').waitFor()
  assert.equal(await page.getByRole('listitem').count(), 2)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
} finally {
  await browser.close()
}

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
  assert.equal(await page.locator('nav button').count(), 8)
  assert.equal(await page.locator('nav .upcoming[aria-disabled="true"]').count(), 0)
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
  await page.getByLabel('專案名稱', {exact: true}).fill('shop-app')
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

  // Dirty guard: cancel switching preserves draft; accept discards and switches
  await page.getByLabel('首頁標題（project.json）').fill('未儲存標題')
  await page.getByText('尚未儲存').waitFor()
  let nextAction = 'dismiss'
  page.on('dialog', async d => { if (nextAction === 'dismiss') await d.dismiss(); else await d.accept() })
  await page.getByRole('listitem').filter({hasText: 'shop-app'}).getByRole('button', {name: '開啟'}).click()
  assert.equal(await page.getByLabel('首頁標題（project.json）').inputValue(), '未儲存標題')
  await page.getByText('目前專案：payment-demo').first().waitFor()
  nextAction = 'accept'
  await page.getByRole('listitem').filter({hasText: 'shop-app'}).getByRole('button', {name: '開啟'}).click()
  await page.getByText('已開啟專案：shop-app').waitFor()

  // Save writes only to shop-app
  await page.getByLabel('首頁標題（project.json）').fill('商店後台')
  await page.getByRole('button', {name: '儲存規格'}).click()
  await page.getByText('已儲存規格。').waitFor()
  await page.reload()
  assert.equal(await page.getByLabel('首頁標題（project.json）').inputValue(), '商店後台')

  // Reject duplicate name and path traversal
  assert.equal((await fetch(endpoint + '/api/projects/create', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({name: 'shop-app'})
  })).status, 409)
  assert.equal((await fetch(endpoint + '/api/projects/open', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({path: existingDir + '/../escape'})
  })).status, 400)
  assert.equal((await fetch(endpoint + '/api/projects/create', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({name: '../escape'})
  })).status, 400)
  assert.equal((await fetch(endpoint + '/api/projects/save', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({revision: 'stale', spec: {}})
  })).status, 409)

  // Template library: search, empty state, preview, cancel, and create two isolated copies
  await page.getByRole('button', {name: '範本庫'}).click()
  await page.getByLabel('搜尋範本').fill('不存在的範本')
  await page.getByText('找不到符合的範本。').waitFor()
  await page.getByLabel('搜尋範本').fill('金流')
  await page.getByRole('button', {name: '預覽與建立'}).first().click()
  await page.getByText('僅支援模擬交易與測試資料').waitFor()
  await page.getByLabel('新專案名稱').fill('cancelled-app')
  await page.getByRole('button', {name: '取消'}).click()
  await page.getByRole('button', {name: '預覽與建立'}).first().click()
  await page.getByLabel('新專案名稱').fill('tpl-one')
  await page.getByRole('button', {name: '從範本建立專案'}).click()
  await page.getByText('已建立並開啟專案：tpl-one').waitFor()
  await page.getByLabel('首頁標題（project.json）').fill('副本一')
  await page.getByRole('button', {name: '儲存規格'}).click()
  await page.getByText('已儲存規格。').waitFor()
  await page.getByRole('button', {name: '範本庫'}).click()
  await page.getByRole('button', {name: '預覽與建立'}).first().click()
  await page.getByLabel('新專案名稱').fill('tpl-two')
  await page.getByRole('button', {name: '從範本建立專案'}).click()
  await page.getByText('已建立並開啟專案：tpl-two').waitFor()
  assert.equal(await page.getByLabel('首頁標題（project.json）').inputValue(), '金流管理')
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)

  // Studio: reorder (mouse drag + touch drag at 360px + keyboard), binding change, live diff, cancel, save, reload
  await page.locator('#brand-version').filter({hasText: /v0\.1\.0 \(/}).waitFor()
  await page.getByRole('button', {name: 'Studio'}).click()
  await page.getByRole('heading', {level: 1, name: 'Studio'}).waitFor()
  await page.locator('#studio-preview > *').first().waitFor()
  const blockRows = page.locator('#studio-blocks li')
  const handles = page.locator('#studio-blocks [data-drag-handle]')
  await handles.nth(1).dragTo(handles.nth(2))
  assert.ok((await blockRows.nth(1).innerText()).includes('每日趨勢'))
  // Real touch pointer drag (matches DevTools 360px mobile emulation & real touch screens)
  await page.evaluate(() => {
    const els = document.querySelectorAll('#studio-blocks [data-drag-handle]')
    const r1 = els[1].getBoundingClientRect()
    const r2 = els[2].getBoundingClientRect()
    els[1].dispatchEvent(new PointerEvent('pointerdown', {bubbles: true, cancelable: true, pointerType: 'touch', clientX: r1.left + r1.width / 2, clientY: r1.top + r1.height / 2}))
    window.dispatchEvent(new PointerEvent('pointermove', {bubbles: true, cancelable: true, pointerType: 'touch', clientX: r2.left + r2.width / 2, clientY: r2.top + r2.height / 2}))
    window.dispatchEvent(new PointerEvent('pointerup', {bubbles: true, cancelable: true, pointerType: 'touch', clientX: r2.left + r2.width / 2, clientY: r2.top + r2.height / 2}))
  })
  assert.ok((await blockRows.nth(1).innerText()).includes('統計卡片'))
  await handles.nth(1).dragTo(handles.nth(2))
  assert.ok((await blockRows.nth(1).innerText()).includes('每日趨勢'))
  await page.locator('#studio-diff').filter({hasText: 'line_chart'}).waitFor()
  await page.getByRole('button', {name: '取消變更'}).click()
  await page.getByText('已還原未儲存的積木變更。').waitFor()
  assert.ok((await blockRows.nth(1).innerText()).includes('統計卡片'))
  await blockRows.nth(1).getByRole('button', {name: '下移'}).click()
  assert.ok((await blockRows.nth(1).innerText()).includes('每日趨勢'))
  await page.locator('#studio-diff').filter({hasText: 'line_chart'}).waitFor()
  await page.getByRole('button', {name: '取消變更'}).click()
  await page.getByText('已還原未儲存的積木變更。').waitFor()
  assert.ok((await blockRows.nth(1).innerText()).includes('統計卡片'))
  await blockRows.nth(1).getByRole('button', {name: '下移'}).click()
  await blockRows.nth(1).getByRole('combobox').selectOption('revenue.captured')
  await page.getByRole('button', {name: '儲存規格'}).click()
  await page.getByText('已儲存規格。').waitFor()
  await page.reload()
  await page.getByRole('button', {name: 'Studio'}).click()
  assert.ok((await blockRows.nth(1).innerText()).includes('每日趨勢'))
  assert.equal(await blockRows.nth(1).getByRole('combobox').inputValue(), 'revenue.captured')
  await page.getByRole('button', {name: '首頁'}).click()

  // Permissions matrix: add role, toggle permission, reject revoking referenced read op, save
  await page.getByRole('button', {name: '權限'}).click()
  await page.getByRole('heading', {level: 1, name: '權限'}).waitFor()
  await page.getByLabel('manager revenue.read').uncheck()
  await page.getByRole('button', {name: '儲存權限'}).click()
  await page.locator('#perm-status.error').waitFor()
  await page.getByRole('button', {name: '取消變更'}).click()
  await page.getByPlaceholder('auditor').fill('auditor')
  await page.getByRole('button', {name: '新增角色'}).click()
  await page.getByLabel('auditor orders.list').check()
  await page.locator('#perm-diff').filter({hasText: 'auditor'}).waitFor()
  await page.getByRole('button', {name: '儲存權限'}).click()
  await page.getByText('已儲存規格。').waitFor()
  await page.reload()
  await page.getByRole('button', {name: '權限'}).click()
  assert.equal(await page.getByLabel('auditor orders.list').isChecked(), true)
  await page.getByRole('button', {name: '首頁'}).click()

  // Database view: schema, pending migration preview, PostgreSQL read-only notice, unconfirmed restore rejected
  await page.getByRole('button', {name: '資料庫'}).click()
  await page.getByRole('heading', {level: 1, name: '資料庫'}).waitFor()
  await page.getByText('PostgreSQL：未設定（唯讀狀態檢視').waitFor()
  await page.locator('#db-tables').filter({hasText: 'orders'}).waitFor()
  await page.locator('#db-migrations').filter({hasText: 'CREATE TABLE orders'}).waitFor()
  assert.equal((await fetch(endpoint + '/api/projects/database/restore', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({confirm: false})
  })).status, 400)
  await page.getByRole('button', {name: '首頁'}).click()

  // AI settings: capability matrix, credential rejection, mock probe scenarios, persistence
  await page.getByRole('button', {name: '系統設定'}).click()
  await page.getByRole('heading', {level: 2, name: 'AI 供應商與模型'}).waitFor()
  await page.getByLabel('供應商').selectOption('openai')
  assert.equal(await page.getByLabel('思考強度').isDisabled(), true)
  await page.locator('#ai-note').filter({hasText: '不支援思考強度'}).waitFor()
  assert.equal((await fetch(endpoint + '/api/ai/preferences', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({provider: 'openai', model: 'gpt-4.1-mini', effort: '', api_key: 'sk-secret'})
  })).status, 400)
  assert.equal((await fetch(endpoint + '/api/ai/preferences', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({provider: 'openai', model: 'gpt-4.1-mini', effort: 'high'})
  })).status, 400)
  await page.getByLabel('供應商').selectOption('mock')
  await page.getByLabel('思考強度').selectOption('high')
  await page.getByRole('button', {name: '儲存 AI 偏好'}).click()
  await page.getByText('已儲存 AI 非敏感偏好。').waitFor()
  await page.getByRole('button', {name: '模擬連線檢查'}).click()
  await page.getByText('ok (fallback=false, data_sent=false)').waitFor()
  for (const [scenario, expected] of [['unauthorized', 401], ['rate_limited', 429], ['timeout', 504]]) {
    const r = await fetch(endpoint + '/api/ai/probe', {
      method: 'POST',
      headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
      body: JSON.stringify({scenario})
    })
    assert.equal(r.status, expected)
    const body = await r.json()
    assert.equal(body.fallback_used, false)
    assert.equal(body.data_sent, false)
  }
  await page.getByRole('button', {name: '首頁'}).click()

  // AI chat: clarify vague prompt, reject invalid proposal, preview/discard, apply & undo
  await page.getByRole('button', {name: 'AI 對話'}).click()
  await page.getByRole('heading', {level: 1, name: 'AI 對話'}).waitFor()
  await page.locator('#ai-chat-context').filter({hasText: 'mock-local'}).waitFor()
  await page.locator('#ai-prompt').fill('幫我改')
  await page.getByRole('button', {name: '產生提案'}).click()
  await page.getByText('請說明要修改哪個區塊或標題').waitFor()
  assert.equal((await fetch(endpoint + '/api/projects/ai-propose', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({prompt: 'bad', proposed_spec: {spec_version: '9.9', project: 'tpl-two'}})
  })).status, 400)
  await page.locator('#ai-prompt').fill('標題改為 營運總覽')
  await page.getByRole('button', {name: '產生提案'}).click()
  await page.locator('#ai-proposal-diff').filter({hasText: '營運總覽'}).waitFor()
  await page.getByRole('button', {name: '捨棄提案'}).click()
  await page.getByText('已捨棄提案，原規格未修改。').waitFor()
  await page.locator('#ai-prompt').fill('標題改為 營運總覽')
  await page.getByRole('button', {name: '產生提案'}).click()
  await page.getByRole('button', {name: '確認套用'}).click()
  await page.getByText('已儲存規格。').waitFor()
  await page.getByRole('button', {name: '復原上次變更'}).click()
  await page.getByText('已復原上次規格變更。').waitFor()
  await page.getByRole('button', {name: '首頁'}).click()
  assert.equal(await page.getByLabel('首頁標題（project.json）').inputValue(), '金流管理')

  // Release view: build metadata, protected release gate, explicit confirm required
  await page.getByRole('button', {name: '發布'}).click()
  await page.getByRole('heading', {level: 1, name: '發布'}).waitFor()
  await page.locator('#rel-gate-info').filter({hasText: 'linux-x64'}).waitFor()
  await page.locator('#rel-status.error').filter({hasText: 'install Rust cargo and Node.js npm'}).waitFor()
  assert.equal(await page.getByRole('button', {name: '申請發布'}).isDisabled(), true)
  assert.equal((await fetch(endpoint + '/api/projects/release', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({confirm: false})
  })).status, 400)
  assert.equal((await fetch(endpoint + '/api/projects/build', {
    method: 'POST',
    headers: {'Content-Type': 'application/json', 'Origin': endpoint, 'X-Platform-Request': '1'},
    body: JSON.stringify({mode: 'invalid'})
  })).status, 400)
  await page.locator('#rel-confirm').check()
  await page.getByRole('button', {name: '申請發布'}).click()
  await page.locator('#rel-status.error').filter({hasText: 'protected release gate'}).waitFor()
  await page.getByRole('button', {name: '首頁'}).click()

  // Close current project returns indicator to empty while keeping recent list
  await page.getByRole('button', {name: '關閉目前專案'}).click()
  await page.getByText('尚未開啟專案').waitFor()
  assert.equal(await page.getByRole('listitem').count(), 4)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
} finally {
  await browser.close()
}

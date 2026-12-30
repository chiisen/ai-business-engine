// #65：先 cargo build --locked，再執行 node tests/ai-offline.mjs。
// 使用 templates/web 已安裝的 Playwright 和 Chromium，僅測本機模擬流程。
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {mkdtemp, readFile, rm} from 'node:fs/promises'
import {createRequire} from 'node:module'
import {tmpdir} from 'node:os'
import {join, resolve} from 'node:path'
import {createInterface} from 'node:readline'

const {chromium} = createRequire(new URL('../templates/web/package.json', import.meta.url))('@playwright/test')
const root = await mkdtemp(join(tmpdir(), 'ai-offline-'))
const engine = resolve('target/debug/business-engine' + (process.platform === 'win32' ? '.exe' : ''))
const platform = spawn(engine, ['platform'], {
  cwd: root,
  env: {BUSINESS_ENGINE_HOME: root, DEMO_HEADLESS: '1', SystemRoot: process.env.SystemRoot}
})
let browser
try {
  const [origin] = await once(createInterface({input: platform.stderr}), 'line')
  assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/)
  async function post(path, value, status) {
    const response = await fetch(origin + '/api/' + path, {
      method: 'POST', redirect: 'error',
      headers: {'Content-Type': 'application/json', Origin: origin, 'X-Platform-Request': '1'},
      body: JSON.stringify(value)
    })
    assert.equal(response.status, status, path)
    return response.json()
  }
  async function probe(scenario, code) {
    const result = await post('ai/probe', {scenario}, code)
    assert.equal(result.status, scenario)
    assert.equal(result.data_sent, false)
    assert.equal(result.fallback_used, false)
  }
  await probe('unconfigured', 400)
  // 僅儲存非敏感偏好。此版本的 probe 在本機直接拒絕非 mock，沒有供應商連線。
  await post('ai/preferences', {provider: 'openai', model: 'gpt-4.1-mini', effort: ''}, 200)
  await probe('credential_required', 400)
  const mock = {provider: 'mock', model: 'mock-local', effort: 'low'}
  await post('ai/preferences', mock, 200)
  for (const [scenario, code] of [['unauthorized', 401], ['rate_limited', 429], ['timeout', 504]]) {
    await probe(scenario, code)
  }
  const config = await fetch(origin + '/api/ai/config', {redirect: 'error'})
  assert.deepEqual((await config.json()).selected, mock)
  browser = await chromium.launch({executablePath: process.env.CHROMIUM_PATH})
  const page = await browser.newPage({serviceWorkers: 'block'})
  page.setDefaultTimeout(5000)
  let external = 0
  await page.route('**/*', route => {
    if (new URL(route.request().url()).origin === origin) return route.continue()
    external++
    return route.abort()
  })
  await page.goto(origin)
  const click = name => page.getByRole('button', {name, exact: true}).click()
  await page.getByLabel('專案名稱', {exact: true}).fill('offline-app')
  await click('建立專案')
  await page.getByText('已建立並開啟專案：offline-app').waitFor()
  const spec = () => readFile(join(root, 'projects/offline-app/project.json'), 'utf8')
  const before = await spec()
  const invalid = {...JSON.parse(before), spec_version: '9.9'}
  const rejected = await post('projects/ai-propose', {proposed_spec: invalid}, 400)
  assert.equal(rejected.valid, false)
  assert.equal(await spec(), before)
  await click('AI 對話')
  await page.locator('#ai-prompt').fill('標題改為 離線提案')
  await click('產生提案')
  await page.locator('#ai-proposal-diff').filter({hasText: '離線提案'}).waitFor()
  await click('捨棄提案')
  await page.getByText('已捨棄提案，原規格未修改。').waitFor()
  assert.equal(await spec(), before)
  await click('首頁')
  await page.getByLabel('首頁標題（project.json）').fill('手動修改')
  await click('儲存規格')
  await page.getByText('已儲存規格。').waitFor()
  assert.equal(JSON.parse(await spec()).pages[0].title, '手動修改')
  assert.equal(external, 0)
  console.log('PASS #65 offline only: probes, invalid spec, discard, manual save, browser origin')
} finally {
  platform.kill()
  if (platform.exitCode === null && platform.signalCode === null) await once(platform, 'exit')
  await browser?.close()
  await rm(root, {recursive: true, force: true})
}

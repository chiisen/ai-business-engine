import assert from 'node:assert/strict'
import {spawn, execFileSync} from 'node:child_process'
import {once} from 'node:events'
import {readFile} from 'node:fs/promises'
import {join} from 'node:path'
import {createInterface} from 'node:readline'
import {chromium} from '@playwright/test'

const root = process.argv[2]
const spec = JSON.parse(await readFile(join(root, 'project.json'), 'utf8'))
const report = spec.reports[0].id
const crm = report === 'due'
const win = process.platform === 'win32'
for (const args of [['ci','--ignore-scripts','--no-audit'], ['run','build']]) {
  execFileSync(win ? 'npm.cmd' : 'npm', args, {cwd:join(root,'web'), stdio:'inherit', shell:win})
}
execFileSync('cargo', ['build','--locked','--target-dir','target'], {cwd:root, stdio:'inherit'})
const binary = join(root, 'target/debug', spec.project + (win ? '.exe' : ''))
const browser = await chromium.launch()
const uuid = n => '00000000-0000-0000-0000-' + String(n).padStart(12,'0')
try {
  for (const role of ['manager','report_reader']) {
    const app = spawn(binary, [], {cwd:root, env:{APP_ROLE:role, SystemRoot:process.env.SystemRoot}})
    const page = await browser.newPage()
    try {
      const [origin] = await once(createInterface({input:app.stderr}), 'line')
      assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/)
      await page.goto(origin)
      await page.locator('h2').first().waitFor()
      const path = '/reports/' + report
      const at = '2026-12-27T00:00:00Z'
      const params = crm ? '?at=' + at : ''
      if (role === 'manager') {
        assert.equal((await page.request.get(origin + path + params)).status(), 403)
        assert.equal(await page.locator('a[href="#' + report + '_summary"]').count(), 0)
        const create = async (entity, data) => {
          const res = await page.request.post(origin + '/entities/' + entity, {
            data, headers:{Origin:origin, 'X-Demo-Request':'1'}
          })
          assert.ok(res.ok(), await res.text())
        }
        if (crm) await create('customers', {id:uuid(7),name:'Sample',email:'demo@example.invalid',status:'active'})
        for (const n of [1,2,3]) {
          if (crm) {
            await create('follow_ups', {id:uuid(n),customer_id:uuid(7),summary:'Demo',
              next_follow_up_at:'2026-12-2' + (5 + n) + 'T00:00:00Z',created_at:at})
          } else {
            await create('products', {id:uuid(n),sku:'item-'+n,name:'Sample',stock:n,low_stock_threshold:2})
          }
        }
      } else {
        await page.locator('a[href="#' + report + '_summary"]').click()
        const card = page.locator('[data-report]')
        await card.locator('output').waitFor()
        for (const expected of [2,1,0]) {
          const group = expected === 0 ? 'missing' : !crm && expected === 1 ? 'item-1' : ''
          await card.locator('input[type=text],input:not([type])').fill(group)
          if (crm) await card.locator('[type=datetime-local]').fill(
            expected === 1 ? '2026-12-26T00:00' : '2026-12-27T00:00')
          const pending = page.waitForResponse(res => new URL(res.url()).pathname === path)
          await card.locator('button').click()
          const res = await pending
          assert.equal((await res.json()).count, expected)
          await card.locator('output').filter({hasText:new RegExp('^' + expected + '$')}).waitFor()
        }
        console.log('PASS', report, 'Vue and API: 2, 1, 0')
      }
    } finally {
      app.kill()
      if (app.exitCode === null && app.signalCode === null) await once(app,'exit')
      await page.close()
    }
  }
} finally {
  await browser.close()
}

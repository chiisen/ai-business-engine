import assert from 'node:assert/strict'
import {chromium} from '@playwright/test'

const urls = process.argv.slice(2)
assert.equal(urls.length, 2)
const browser = await chromium.launch()
try {
  for (const url of urls) {
    const page = await browser.newPage({viewport:{width:320,height:640}})
    page.setDefaultTimeout(8000)
    const requests = []
    page.on('request', req => {
      if (req.url().includes('/entities/')) requests.push(req.url())
    })
    await page.goto(url + '/#restricted')
    await page.getByRole('alert').waitFor()
    assert.deepEqual(requests, [])
    assert.equal(await page.evaluate(async () => (await fetch('/entities/private_contacts',
      {headers:{'X-Demo-Request':'1'}})).status), 403)
    const open = async name => {
      const link = page.getByRole('link', {name})
      await link.focus()
      await page.keyboard.press('Enter')
      await page.getByRole('heading',{name,exact:true}).waitFor()
    }
    await open('Overview')
    await page.getByText('查無資料',{exact:true}).first().waitFor()
    assert.deepEqual(await page.locator('h2').allTextContents(), ['follow_ups','customers'])
    assert.equal(await page.locator('[data-entity="follow_ups"] form:not([role])').count(),0)
    assert.equal(await page.locator('[data-entity="customers"] form:not([role])').count(),1)
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    await open('Directory')
    await page.reload()
    await page.getByText('查無資料',{exact:true}).waitFor()
    assert.deepEqual(await page.locator('h2').allTextContents(), ['customers'])
    await page.goBack()
    await page.getByRole('heading',{name:'Overview'}).waitFor()
    await page.goForward()
    await page.getByText('查無資料',{exact:true}).waitFor()
    const search = page.getByRole('searchbox')
    let release
    const pending = new Promise(resolve => { release = resolve })
    await page.route('**/entities/customers?*', async route => {
      const params = new URL(route.request().url()).searchParams
      if (params.get('q') === 'error') {
        await pending
        return route.fulfill({status:500})
      }
      const n = params.get('page')
      return route.fulfill({json:{items:[{id:'row-'+n}],more:n==='1'}})
    })
    await search.fill('error')
    await search.press('Enter')
    await page.locator('[data-entity] [role=status]').filter({hasText:'載入'}).waitFor()
    release()
    await page.getByRole('alert').waitFor()
    await search.fill('filter')
    await search.press('Enter')
    await page.getByText('row-1').waitFor()
    await page.locator('[data-entity] nav button').last().click()
    await page.getByText('row-2').waitFor()
    const draft = page.locator('form:not([role]) input').first()
    await draft.fill('draft')
    await page.locator('header button').click()
    await page.locator('.settings select').first().selectOption('dark')
    await page.locator('.settings select').last().selectOption('en')
    await page.locator('header button').click()
    assert.equal(await draft.inputValue(),'draft')
    assert.equal(await search.inputValue(),'filter')
    assert.equal(await page.locator('nav span').innerText(),'Page 2')
    await page.close()
  }
  console.log('PASS preview and standalone pages')
} finally {
  await browser.close()
}

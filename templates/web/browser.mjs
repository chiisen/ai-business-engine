import {chromium} from '@playwright/test'
import assert from 'node:assert/strict'
const browser = await chromium.launch({executablePath:process.env.CHROMIUM_PATH})
try {
 const page = await browser.newPage({viewport:{width:360,height:780}})
 page.setDefaultTimeout(5000)
 await page.goto(process.argv[2])
 await page.getByText('查無訂單').waitFor()
 assert.equal(await page.getByText('新增訂單').count(),0)
 let resume
 const gate=new Promise(resolve=>resume=resolve)
 await page.route('**/orders?*',async route=>{
   await gate
   await route.fulfill({json:{orders:[{id:'<img src=x onerror=alert(1)>',amount:1200,created_at:'2026-01-01',status:'pending'}],more:true}})
 })
 await page.getByRole('button',{name:'搜尋'}).click()
 await page.getByText('載入中…').waitFor()
 resume()
 await page.getByText('<img src=x onerror=alert(1)>').waitFor()
 assert.equal(await page.locator('img').count(),0)
 await page.getByText('下一頁').click()
 await page.getByText('第 2 頁').waitFor()
 assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
 await page.route('**/orders?*',route=>route.fulfill({status:403,json:{error:403}}))
 await page.getByText('上一頁').click()
 await page.getByRole('alert').waitFor()
} finally {await browser.close()}

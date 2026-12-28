import {writeFile} from 'node:fs/promises'
import {chromium} from '@playwright/test'
import assert from 'node:assert/strict'
const browser = await chromium.launch({executablePath:process.env.CHROMIUM_PATH})
async function check() {
 const page = await browser.newPage({viewport:{width:360,height:780},colorScheme:'dark'})
 page.setDefaultTimeout(5000)
 await page.goto(process.argv[2])
 if(process.argv[3]==='restart'){
   await page.getByRole('button',{name:'Settings'}).click()
   assert.equal(await page.getByLabel('Theme').inputValue(),'dark')
   assert.equal(await page.getByLabel('Language').inputValue(),'en')
   await page.locator('html[lang=en][data-theme=dark]').waitFor({state:'attached'})
   await page.route('**/preferences',route=>route.fulfill({json:{theme:'unsupported',language:'unsupported'}}))
   await page.emulateMedia({colorScheme:'light'})
   await page.reload()
   await page.getByRole('button',{name:'系統設定'}).click()
   await page.getByLabel('主題').and(page.locator(':enabled')).waitFor()
   assert.equal(await page.getByLabel('主題').inputValue(),'system')
   assert.equal(await page.getByLabel('語言').inputValue(),'zh-TW')
   await page.locator('html[lang=zh-TW][data-theme=light]').waitFor({state:'attached'})
   return
 }
 await page.locator('article').first().waitFor()
 await page.locator('html[lang=zh-TW][data-theme=dark]').waitFor({state:'attached'})
 assert.equal(await page.locator('article').count(),20)
 const endpoint=process.argv[2]
 assert.equal((await fetch(endpoint+'/orders')).status,403)
 assert.equal((await fetch(endpoint+'/',{headers:{Origin:'https://other.invalid'}})).status,403)
 assert.equal(await page.evaluate(async()=> (await fetch('/orders',{method:'POST'})).status),403)
 await page.clock.install({time:new Date('2026-01-31T15:59:00Z')})
 await page.getByRole('button',{name:'模擬付款'}).first().click()
 await page.getByRole('button',{name:'退款'}).first().waitFor()
 await page.clock.pauseAt(new Date('2026-01-31T16:01:00Z'))
 const order=page.locator('article').first()
 const refund=order.getByRole('button',{name:'退款',exact:true})
 let confirmRefund=false
 let refundAmount='300'
 let refundPosts=0
 page.on('dialog',async d=>{
   if(d.type()==='prompt')await d.accept(refundAmount)
   else if(confirmRefund)await d.accept()
   else await d.dismiss()
 })
 page.on('request',r=>{
   if(r.method()==='POST'&&new URL(r.url()).pathname==='/refund')refundPosts++
 })
 await refund.click()
 assert.equal(refundPosts,0)
 confirmRefund=true
 let recordRefund, failRefund
 const recordedRefund=new Promise((resolve,reject)=>{recordRefund=resolve;failRefund=reject})
 let releaseResponse
 const heldResponse=new Promise(resolve=>releaseResponse=resolve)
 const holdResponse=async route=>{
   const result=await route.fetch({timeout:5000}).catch(failRefund)
   if(!result){await route.abort();return}
   recordRefund({status:result.status(),key:route.request().postDataJSON().key})
   await heldResponse
   await route.abort().catch(()=>{})
 }
 await page.route('**/refund',holdResponse)
 await refund.click()
 const recorded=await recordedRefund
 assert.equal(recorded.status,200)
 await page.getByText('載入中…',{exact:true}).waitFor()
 await page.clock.runFor(9999)
 assert.equal(await page.getByText('載入中…',{exact:true}).count(),1)
 await page.clock.runFor(1)
 await page.getByRole('status').filter({hasText:'待確認，請勿重複操作'}).waitFor()
 assert.equal(await refund.count(),0)
 assert.equal(refundPosts,1)
 const statusUrl='/refund/'+recorded.key
 const checked=page.waitForResponse(r=>new URL(r.url()).pathname===statusUrl)
 await order.getByRole('button',{name:'查詢退款結果'}).click()
 const result=await checked
 assert.equal(result.request().method(),'GET')
 assert.deepEqual(await result.json(),{state:'success'})
 await page.getByRole('status').filter({hasText:'交易已完成'}).waitFor()
 await page.getByText('部分退款').waitFor()
 assert.equal(refundPosts,1)
 releaseResponse()
 await page.unroute('**/refund',holdResponse)
 refundAmount='901'
 await refund.click()
 await page.getByRole('status').filter({hasText:'交易未完成'}).waitFor()
 assert.equal(await page.getByRole('status').filter({hasText:'交易已完成'}).count(),0)
 assert.equal(refundPosts,2)
 await page.clock.resume()
 await page.getByLabel('起日').fill('2026-01-31')
 await page.getByLabel('迄日（不含）').fill('2026-02-02')
 await page.getByText('查詢營收',{exact:true}).click()
 await page.getByRole('heading',{name:'900'}).waitFor()
 const actual=await page.evaluate(async()=> (await fetch('/revenue?start=2026-01-31&end=2026-02-02')).json())
 assert.deepEqual([
   actual.days.reduce((sum,d)=>sum+d.captured,0),
   actual.days.reduce((sum,d)=>sum+d.refunded,0),
   actual.days.reduce((sum,d)=>sum+d.net,0)
 ],[1200,300,900])
 const csv=await page.evaluate(async()=> (await fetch('/revenue/csv?start=2026-01-31&end=2026-02-02')).text())
 assert.ok(csv.includes('1200,0,1200')&&csv.includes('0,300,-300'))
 await page.getByRole('button',{name:'匯出 CSV'}).waitFor()
 await page.getByRole('button',{name:'匯出 XLSX'}).waitFor()
 const sheet=await page.request.get(endpoint+'/revenue/xlsx?start=2026-01-31&end=2026-02-02')
 assert.equal(sheet.status(),200)
 await writeFile('test.xlsx',await sheet.body())
 assert.equal((await sheet.body()).toString('ascii',0,2),'PK')
 await page.getByLabel('起日').fill('2026-02-03')
 await page.getByLabel('迄日（不含）').fill('2026-02-05')
 await page.getByText('查詢營收',{exact:true}).click()
 await page.getByRole('status').filter({hasText:'超過可精確顯示的金額上限'}).waitFor()
 assert.equal(await page.locator('.revenue h2').count(),0)
 for (const format of ['', '/csv', '/xlsx']) {
   const rejected=await page.request.get(`${endpoint}/revenue${format}?start=2026-02-03&end=2026-02-05`)
   assert.equal(rejected.status(),400)
   assert.deepEqual(await rejected.json(),{error:400,reason:'revenue_amount_limit'})
 }
 const [exportStart,limitEnd,overLimitEnd]=process.argv.slice(3)
 await page.getByLabel('起日').fill(exportStart)
 await page.getByLabel('迄日（不含）').fill(limitEnd)
 for (const format of ['csv','xlsx']) {
   const downloaded=page.waitForEvent('download')
   await page.getByRole('button',{name:`匯出 ${format.toUpperCase()}`}).click()
   const file=await downloaded
   assert.equal(file.suggestedFilename(),`revenue.${format}`)
   await file.saveAs(`export-limit.${format}`)
 }
 const errorDownloads=[]
 page.on('download',file=>errorDownloads.push(file))
 await page.getByLabel('迄日（不含）').fill(overLimitEnd)
 for (const format of ['csv','xlsx']) {
   const rejected=page.waitForResponse(r=>new URL(r.url()).pathname===`/revenue/${format}`)
   await page.getByRole('button',{name:`匯出 ${format.toUpperCase()}`}).click()
   const response=await rejected
   assert.equal(response.status(),413)
   assert.equal(response.headers()['content-disposition'],undefined)
   assert.deepEqual(await response.json(),{error:413,reason:'revenue_export_day_limit'})
   await page.getByRole('status').filter({hasText:'有資料的日期超過匯出上限，請縮小日期範圍。'}).waitFor()
 }
 assert.equal(errorDownloads.length,0)
 await page.reload()
 await page.getByRole('searchbox').fill('missing')
 await page.getByRole('button',{name:'搜尋'}).click()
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
 await page.route('**/permissions',route=>route.fulfill({json:['orders.list','orders.update','revenue.read']}))
 await page.getByText('下一頁').click()
 await page.getByText('第 2 頁').waitFor()
 assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
 await page.getByText('期間內無帳務事件').waitFor()
 await page.route('**/revenue?*',route=>route.fulfill({json:{days:[{day:'2026-01-31',net:1200},{day:'2026-02-01',net:-300}],net:900}}))
 await page.getByLabel('起日').fill('2026-01-31')
 await page.getByLabel('迄日（不含）').fill('2026-02-02')
 await page.getByText('查詢營收',{exact:true}).click()
 await page.getByRole('heading',{name:'900'}).waitFor()
 assert.equal(await page.locator('circle').count(),2)
 assert.equal(await page.getByRole('button',{name:'匯出 CSV'}).count(),0)
 assert.equal(await page.getByRole('button',{name:'匯出 XLSX'}).count(),0)
 await page.getByRole('searchbox').fill('未送出')
 const amount=page.getByLabel('訂單金額').first()
 await amount.fill('1400')
 let requests=0
 page.on('request',request=>{
   if (/\/(orders|revenue|simulate|refund)(?:[/?]|$)/.test(new URL(request.url()).pathname)) requests++
 })
 async function savePreference(change){
   const response=page.waitForResponse(r=>r.url().endsWith('/preferences')&&r.request().method()==='POST')
   await change()
   assert.equal((await response).status(),204)
 }
 const settings=page.getByRole('button',{name:'系統設定'})
 await settings.focus()
 await page.keyboard.press('Enter')
 assert.equal(await page.getByRole('heading',{name:'系統設定'}).evaluate(el=>el===document.activeElement),true)
 const theme=page.getByLabel('主題')
 assert.equal(await theme.inputValue(),'system')
 await page.keyboard.press('Tab')
 assert.equal(await page.getByRole('button',{name:'返回工作區'}).evaluate(el=>el===document.activeElement),true)
 await page.keyboard.press('Tab')
 assert.equal(await theme.evaluate(el=>el===document.activeElement),true)
 await savePreference(()=>theme.selectOption('light'))
 await page.locator('html[data-theme=light]').waitFor({state:'attached'})
 await savePreference(()=>theme.selectOption('dark'))
 await page.locator('html[data-theme=dark]').waitFor({state:'attached'})
 await page.keyboard.press('Tab')
 const language=page.getByLabel('語言')
 assert.equal(await language.evaluate(el=>el===document.activeElement),true)
 await savePreference(()=>language.selectOption('en'))
 await page.locator('html[lang=en]').waitFor({state:'attached'})
 const back=page.getByRole('button',{name:'Back to workspace'})
 await back.focus()
 await page.keyboard.press('Enter')
 assert.equal(await page.getByRole('button',{name:'Settings'}).evaluate(el=>el===document.activeElement),true)
 assert.equal(await page.getByRole('searchbox').inputValue(),'未送出')
 assert.equal(await page.getByLabel('Order amount').first().inputValue(),'1400')
 assert.equal(await page.getByLabel('Start date').inputValue(),'2026-01-31')
 assert.equal(await page.getByLabel('End date (excluded)').inputValue(),'2026-02-02')
 await page.getByRole('heading',{name:'900'}).waitFor()
 await page.getByText('Page 2').waitFor()
 assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
 assert.equal(requests,0)
 await page.getByRole('button',{name:'Settings'}).click()
 await savePreference(()=>page.getByLabel('Language').selectOption('zh-TW'))
 await page.getByRole('button',{name:'返回工作區'}).click()
 assert.equal(await page.getByLabel('起日').inputValue(),'2026-01-31')
 await page.getByRole('heading',{name:'900'}).waitFor()
 await page.getByText('第 2 頁').waitFor()
 await page.route('**/revenue?*',route=>route.fulfill({status:500,json:{error:500}}))
 await page.getByText('查詢營收',{exact:true}).click()
 await page.getByText('營收查詢失敗').waitFor()
 await page.route('**/orders?*',route=>route.fulfill({status:403,json:{error:403}}))
 await page.getByText('上一頁').click()
 await page.getByRole('alert').waitFor()
 await page.route('**/permissions',route=>route.fulfill({json:['orders.list']}))
 await page.reload()
 await page.getByRole('alert').waitFor()
 assert.equal(await page.locator('.revenue').count(),0)
 await page.getByRole('button',{name:'系統設定'}).click()
 assert.equal(await page.getByLabel('主題').inputValue(),'dark')
 await savePreference(()=>page.getByLabel('主題').selectOption('system'))
 await page.emulateMedia({colorScheme:'light'})
 await page.locator('html[data-theme=light]').waitFor({state:'attached'})
 await savePreference(()=>page.getByLabel('主題').selectOption('dark'))
 await savePreference(()=>page.getByLabel('語言').selectOption('en'))
}
try {await check()} finally {await browser.close()}

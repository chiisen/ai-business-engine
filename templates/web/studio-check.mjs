import {chromium} from '@playwright/test'
import assert from 'node:assert/strict'
const browser=await chromium.launch({executablePath:process.env.CHROMIUM_PATH})
try{
 const page=await browser.newPage()
 page.setDefaultTimeout(6000)
 await page.goto(process.argv[2])
 const editor=page.locator('[draggable=true]')
 await editor.nth(1).dragTo(editor.nth(2))
 assert.ok((await editor.nth(1).innerText()).includes('每日趨勢'))
 await page.getByLabel('統計卡片資料').selectOption('revenue.captured')
 await page.getByText('儲存規格').click()
 await page.getByText('已儲存').waitFor()
 const other=await browser.newPage()
 await other.goto(process.argv[2])
 await other.getByText('儲存規格').click()
 await other.getByText('驗證失敗或規格已更新',{exact:false}).waitFor({timeout:5000})
}finally{await browser.close()}

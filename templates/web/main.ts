import {editor} from './studio'
import '@fontsource-variable/noto-sans-tc/index.css'
import { Revenue } from "./revenue"
import { createApp, h, ref } from 'vue'
import { list, request, type Order } from './client'
import './style.css'

const money = new Intl.NumberFormat('zh-TW', { style:'currency', currency:'TWD', maximumFractionDigits:0 })
const labels:Record<string,string> = {
  paid:'已付款', pending:'待付款', failed:'失敗', unknown:'待確認',
  partially_refunded:'部分退款', refunded:'已退款'
}
const button = (label:string, onClick:()=>void, disabled=false) => h('button',{type:'button',onClick,disabled},label)
createApp({
  setup(){
    const system=matchMedia('(prefers-color-scheme: dark)')
    const theme=ref(localStorage.getItem('theme') || 'system')
    const paint=()=>document.documentElement.dataset.theme=theme.value==='system'?(system.matches?'dark':'light'):theme.value
    paint()
    system.addEventListener('change',paint)
    const orders = ref<Order[]>([])
    const query = ref('')
    const page = ref(1)
    const more = ref(false)
    const busy = ref(true)
    const failure = ref(false)
    const permissions = ref<string[]>([])
    const can = (op:string) => permissions.value.includes('orders.'+op)
    const notice=ref('')
    const refresh=ref(0)
    async function trade(o:Order,refund=false){
      const amount=refund?Number(prompt('退款金額')):o.amount
      if(!Number.isSafeInteger(amount)||amount<=0)return
      if(refund&&!confirm(`訂單 ${o.id} 確認退款 ${amount} 元？`))return
      const key=crypto.randomUUID()
      busy.value=true
      try {
        const result=await fetch(refund?'/refund':'/simulate',{method:'POST',
          headers:{'Content-Type':'application/json','X-Demo-Request':'1'},
          body:JSON.stringify({order:o.id,key,event:key,amount,currency:o.currency,outcome:'success',
            time:new Date().toISOString().slice(0,19)+'Z'})})
        notice.value=result.ok?'交易已完成':'交易未完成，請核對金額與權限'
      } catch {notice.value='待確認，請勿重複操作'}
      await load(page.value)
      refresh.value++
    }
    let applied = ''
    async function load(target:number){
      busy.value=true
      failure.value=false
      try {
        permissions.value = await request<string[]>('/permissions')
        const data = await list(target,applied)
        orders.value=data.orders
        more.value=data.more
        page.value=target
      } catch { failure.value=true }
      finally { busy.value=false }
    }
    void load(1)
    function edit(id=''){
      return h('form',{onSubmit:async(e:SubmitEvent)=>{
        e.preventDefault()
        const data = new FormData(e.target as HTMLFormElement)
        const key = id || crypto.randomUUID()
        try {
          await request('/orders/'+encodeURIComponent(key),id?'PUT':'POST',Number(data.get('amount')))
          await load(1)
        } catch {failure.value=true}
      }},[h('input',{name:'amount',type:'number',min:1,step:1,required:true,'aria-label':'訂單金額'}),h('button',id?'更新':'新增訂單')])
    }
    return ()=>[
      h('header',[h('div',[h('small','BUSINESS ENGINE'),h('h1','訂單管理')]),
        h('label',['主題　',h('select',{value:theme.value,onChange:(e:Event)=>{
          theme.value=(e.target as HTMLSelectElement).value
          localStorage.setItem('theme',theme.value)
          paint()
        }},Object.entries({system:'跟隨系統',light:'淺色',dark:'深色'}).map(([value,name])=>h('option',{value},name)))])]),
      editor(),
      h(Revenue,{refresh:refresh.value,permissions:permissions.value},{default:()=>
      h('section',[
        h('form',{role:'search',onSubmit:(e:Event)=>{e.preventDefault(); applied=query.value.trim();void load(1)}},[
          h('input',{type:'search',placeholder:'搜尋訂單編號或狀態','aria-label':'搜尋訂單',value:query.value,onInput:(e:Event)=>query.value=(e.target as HTMLInputElement).value}),
          h('button',{disabled:busy.value},'搜尋')
        ]),
        notice.value?h('div',{role:'status'},notice.value):null,
        can('create')?edit():null,
        busy.value?h('p',{role:'status'},'載入中…'):
        failure.value?h('p',{role:'alert'},['無法讀取或更新訂單。',button('重試',()=>load(page.value))]):
        !orders.value.length?h('p',{role:'status'},'查無訂單'):
        h('div',orders.value.map(o=>h('article',{key:o.id},[
          h('div',[h('strong',o.id),h('time',o.created_at)]),
          h('span',labels[o.status]??o.status),h('b',money.format(o.amount)),
          permissions.value.includes('checkout.simulate')&&o.status==='pending'?button('模擬付款',()=>trade(o)):null,
          permissions.value.includes('checkout.refund_mock')&&['paid','partially_refunded'].includes(o.status)?button('退款',()=>trade(o,true)):null,
          can('update')&&o.status==='pending'?edit(o.id):null,
          can('delete')&&o.status==='pending'?button('刪除',async()=>{
            if(confirm('刪除此訂單？'))try{await request('/orders/'+encodeURIComponent(o.id),'DELETE');await load(1)}catch{failure.value=true}
          }):null
        ]))),
        h('nav',[button('上一頁',()=>load(page.value-1),busy.value||page.value===1),h('span',`第 ${page.value} 頁`),button('下一頁',()=>load(page.value+1),busy.value||!more.value)])
      ])})
    ]
  }
}).mount('#app')

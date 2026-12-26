import {editor, project} from './studio'
import '@fontsource-variable/noto-sans-tc/index.css'
import { Revenue } from "./revenue"
import { createApp, h, nextTick, ref, watchEffect } from 'vue'
import {date, money, number, t, type Message} from './i18n'
import {settings} from './settings'
import { list, request, type Order } from './client'
import './style.css'

const statuses = new Set<string>(['paid','pending','failed','unknown','partially_refunded','refunded'])
const button = (label:string, onClick:()=>void, disabled=false) => h('button',{type:'button',onClick,disabled},label)
createApp({
  setup(){
    const renderSettings = settings()
    const showingSettings = ref(false)
    const heading = ref<HTMLElement>()
    const settingsButton = ref<HTMLButtonElement>()
    const title = () => t(showingSettings.value ? 'settings' : project ? 'studio' : 'orders')
    watchEffect(() => { document.title = title() })
    async function openSettings(show:boolean) {
      showingSettings.value = show
      await nextTick()
      if (show) heading.value?.focus()
      else settingsButton.value?.focus()
    }
    const orders = ref<Order[]>([])
    const query = ref('')
    const page = ref(1)
    const more = ref(false)
    const busy = ref(true)
    const failure = ref(false)
    const permissions = ref<string[]>([])
    const can = (op:string) => permissions.value.includes('orders.'+op)
    const notice=ref<Message>()
    const refresh=ref(0)
    async function trade(o:Order,refund=false){
      const amount=refund?Number(prompt(t('refundAmount'))):o.amount
      if(!Number.isSafeInteger(amount)||amount<=0)return
      if(refund&&!confirm(t('confirmRefund',{id:o.id,amount:number(amount)})))return
      const key=crypto.randomUUID()
      busy.value=true
      try {
        const result=await fetch(refund?'/refund':'/simulate',{method:'POST',
          headers:{'Content-Type':'application/json','X-Demo-Request':'1'},
          body:JSON.stringify({order:o.id,key,event:key,amount,currency:o.currency,outcome:'success',
            time:new Date().toISOString().slice(0,19)+'Z'})})
        notice.value=result.ok?'tradeDone':'tradeFailed'
      } catch {notice.value='tradeUnknown'}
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
      }},[h('input',{name:'amount',type:'number',min:1,step:1,required:true,'aria-label':t('orderAmount')}),h('button',id?t('update'):t('createOrder'))])
    }
    const workspace = () => h(Revenue,{refresh:refresh.value,permissions:permissions.value},{default:()=>
      h('section',[
        h('form',{role:'search',onSubmit:(e:Event)=>{e.preventDefault(); applied=query.value.trim();void load(1)}},[
          h('input',{type:'search',placeholder:t('searchPlaceholder'),'aria-label':t('searchOrder'),value:query.value,onInput:(e:Event)=>query.value=(e.target as HTMLInputElement).value}),
          h('button',{disabled:busy.value},t('search'))
        ]),
        notice.value?h('div',{role:'status'},t(notice.value)):null,
        can('create')?edit():null,
        busy.value?h('p',{role:'status'},t('loading')):
        failure.value?h('p',{role:'alert'},[t('orderError'),button(t('retry'),()=>load(page.value))]):
        !orders.value.length?h('p',{role:'status'},t('noOrders')):
        h('div',orders.value.map(o=>h('article',{key:o.id},[
          h('div',[h('strong',o.id),h('time',{datetime:o.created_at},date(o.created_at))]),
          h('span',statuses.has(o.status)?t(o.status as Message):o.status),h('b',money(o.amount)),
          permissions.value.includes('checkout.simulate')&&o.status==='pending'?button(t('simulate'),()=>trade(o)):null,
          permissions.value.includes('checkout.refund_mock')&&['paid','partially_refunded'].includes(o.status)?button(t('refund'),()=>trade(o,true)):null,
          can('update')&&o.status==='pending'?edit(o.id):null,
          can('delete')&&o.status==='pending'?button(t('remove'),async()=>{
            if(confirm(t('confirmRemove')))try{await request('/orders/'+encodeURIComponent(o.id),'DELETE');await load(1)}catch{failure.value=true}
          }):null
        ]))),
        h('nav',[button(t('prev'),()=>load(page.value-1),busy.value||page.value===1),h('span',t('page',{number:number(page.value)})),button(t('next'),()=>load(page.value+1),busy.value||!more.value)])
      ])})
    return ()=>[
      h('header',[
        h('div',[
          h('small','BUSINESS ENGINE'),
          h('h1',{ref:heading,tabindex:-1},title()),
          project ? h('div',[t('project'),': ',project]) : null
        ]),
        showingSettings.value
          ? button(t('back'),()=>openSettings(false))
          : h('button',{type:'button',ref:settingsButton,onClick:()=>openSettings(true)},t('settings'))
      ]),
      showingSettings.value ? renderSettings() : null,
      h('div',{hidden:showingSettings.value},[
        editor(),
        workspace()
      ])
    ]
  }
}).mount('#app')

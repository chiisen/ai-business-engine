import {blocks} from './layout'
import {h, ref, watch, type SetupContext, type PropType, Fragment} from 'vue'
import {request, type ApiError} from './client'
import {date, number, t, type Message} from './i18n'

type Day = {day:string,net:number,captured:number,refunded:number}
type Report = {days:Day[], net:number}
type ExportFormat = 'csv' | 'xlsx'
export const Revenue = {
  props: {refresh:Number,permissions:{type:Array as PropType<string[]>,required:true as const}},
  setup(props:{refresh?:number,permissions:string[]},{slots}:SetupContext){
    const start=ref('2026-11-27'), end=ref('2026-12-27')
    const data=ref<Report>()
    const status=ref<Message>()
    const exportNotice=ref<Message>()
    const exporting=ref(false)
    const period=()=>new URLSearchParams({start:start.value,end:end.value})
    let latest=0
    async function refresh(){
      const id=++latest
      status.value='reportLoading'
      try{
        const report=await request<Report>(`/revenue?${period()}`)
        if(id!==latest)return
        data.value=report
        status.value=report.days.length?undefined:'noEvents'
      }catch(error){
        if(id===latest)status.value=(error as ApiError | undefined)?.reason==='revenue_amount_limit'
          ? 'reportAmountLimit' : 'reportError'
      }
    }
    const allowed=()=>props.permissions.includes('revenue.read')
    const canExport=()=>props.permissions.includes('revenue.export')
    watch([allowed,()=>props.refresh],()=>{if(allowed())void refresh()},{immediate:true})
    async function download(format:ExportFormat){
      if(exporting.value)return
      exporting.value=true
      exportNotice.value=undefined
      try{
        const response=await fetch(`/revenue/${format}?${period()}`)
        if(!response.ok){
          const {reason}=await response.json() as ApiError
          exportNotice.value=reason==='revenue_export_day_limit'?'reportExportDayLimit'
            : reason==='revenue_amount_limit'?'reportAmountLimit':'reportExportError'
          return
        }
        const url=URL.createObjectURL(await response.blob())
        const link=document.createElement('a')
        link.href=url
        link.download=`revenue.${format}`
        link.click()
        // 讓瀏覽器先接手下載，再釋放暫存網址。
        setTimeout(()=>URL.revokeObjectURL(url),1000)
      }catch{exportNotice.value='reportExportError'}
      finally{exporting.value=false}
    }
    function chart(days:Day[],label:string){
      const max=Math.max(1,...days.map(d=>Math.abs(d.net)))
      const points=days.map((d,i)=>[12+i*576/Math.max(days.length-1,1),80-d.net/max*65])
      return h('svg',{viewBox:'0 0 600 160',role:'img','aria-label':t('chart',{metric:label})},[
        h('path',{d:'M0 80H600',stroke:'currentColor','stroke-dasharray':'4 6'}),
        h('polyline',{points:points.map(p=>p.join(',')).join(' '),fill:'none',stroke:'currentColor','stroke-width':3}),
        ...points.map(([cx,cy],i)=>{
          const title = date(days[i].day,true)+' '+number(days[i].net)
          return h('circle',{cx,cy,tabindex:0,'aria-label':title,r:5,fill:'currentColor'},[h('title',title)])
        })
      ])
    }
    return ()=>h(Fragment,blocks.value.map((b,i)=>{
      if(b.permission&&!props.permissions.includes(b.permission))return null
      if(b.type==='data_table')return slots.default?.()
      if(!allowed())return null
      if(b.type==='date_range')return h('section',{class:'revenue'},[
      h('form',{onSubmit:(e:Event)=>{e.preventDefault();void refresh()}},[
        h('label',[t('start'),h('input',{type:'date',required:true,value:start.value,onInput:(e:Event)=>start.value=(e.target as HTMLInputElement).value})]),
        h('label',[t('end'),h('input',{type:'date',required:true,value:end.value,onInput:(e:Event)=>end.value=(e.target as HTMLInputElement).value})]),
        h('button',t('queryRevenue')),
        canExport()?h('button',{type:'button',disabled:exporting.value,onClick:()=>void download('csv')},t('exportCsv')):null,
        canExport()?h('button',{type:'button',disabled:exporting.value,onClick:()=>void download('xlsx')},t('exportXlsx')):null
      ]),
      canExport()&&exportNotice.value?h('p',{role:'status'},t(exportNotice.value)):null,
      ])
      if(status.value||!data.value)return i===blocks.value.findIndex(x=>x.bind)?h('p',{role:'status'},status.value ? t(status.value) : ''):null
      const key=b.bind?.split('.')[1] as 'captured'|'refunded'|'net'
      const days=data.value.days.map(day=>({...day,net:day[key]}))
      const label=t(key==='refunded'?'refund':key)
      return h('section',{class:'revenue'},b.type==='stat_card'?[
        h('small',label+' · TWD'),h('h2',number(days.reduce((sum,d)=>sum+d.net,0)))
      ]:[chart(days,label),h('details',[h('summary',t('daily',{metric:label})),...days.map(d=>h('div',date(d.day,true)+'　'+number(d.net)))])])
    }))
  }
}

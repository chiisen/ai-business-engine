import {h, ref, onMounted, watch} from 'vue'
import {request} from './client'

type Day = {day:string,net:number,captured:number,refunded:number}
type Report = {days:Day[], net:number}
export const Revenue = {
  props: {refresh:Number},
  setup(props:{refresh?:number}){
    const start=ref('2026-11-27'), end=ref('2026-12-27')
    const data=ref<Report>()
    const status=ref('')
    let latest=0
    async function refresh(){
      const id=++latest
      status.value='查詢營收中…'
      try{
        const report=await request<Report>(`/revenue?start=${start.value}&end=${end.value}`)
        if(id!==latest)return
        data.value=report
        status.value=report.days.length?'':'期間內無帳務事件'
      }catch{if(id===latest)status.value='營收查詢失敗'}
    }
    onMounted(refresh)
    watch(()=>props.refresh,refresh)
    function chart(days:Day[]){
      const max=Math.max(1,...days.map(d=>Math.abs(d.net)))
      const points=days.map((d,i)=>[12+i*576/Math.max(days.length-1,1),80-d.net/max*65])
      return h('svg',{viewBox:'0 0 600 160',role:'img','aria-label':'每日淨收款趨勢'},[
        h('path',{d:'M0 80H600',stroke:'currentColor','stroke-dasharray':'4 6'}),
        h('polyline',{points:points.map(p=>p.join(',')).join(' '),fill:'none',stroke:'currentColor','stroke-width':3}),
        ...points.map(([cx,cy],i)=>h('circle',{cx,cy,tabindex:0,'aria-label':days[i].day+' '+days[i].net,r:5,fill:'currentColor'},[h('title',days[i].day+' '+days[i].net)]))
      ])
    }
    return ()=>h('section',{class:'revenue'},[
      h('form',{onSubmit:(e:Event)=>{e.preventDefault();void refresh()}},[
        h('label',['起日',h('input',{type:'date',required:true,value:start.value,onInput:(e:Event)=>start.value=(e.target as HTMLInputElement).value})]),
        h('label',['迄日（不含）',h('input',{type:'date',required:true,value:end.value,onInput:(e:Event)=>end.value=(e.target as HTMLInputElement).value})]),
        h('button','查詢營收')
      ]),
      status.value?h('p',{role:'status'},status.value):data.value?[
        h('small','淨收款 · TWD'),
        h('h2',data.value.net.toLocaleString('zh-TW')),
        chart(data.value.days),
        h('details',[h('summary','每日淨收款'),...data.value.days.map(d=>h('div',d.day+'　'+d.net))])
      ]:null
    ])
  }
}

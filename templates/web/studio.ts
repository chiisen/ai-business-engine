import {h,ref} from 'vue'
import {blocks,type Block} from './layout'
import {t,type Message} from './i18n'

let source=-1
const status=ref<Message>()
const types = new Set(['date_range','stat_card','line_chart','data_table'])
function move(i:number,j:number){
  if(i<0||i===j||j<0||j>=blocks.value.length)return
  const [block]=blocks.value.splice(i,1)
  blocks.value.splice(j,0,block)
}
async function save(){
  try {
    const res=await fetch('/studio',{method:'POST',headers:{'X-Demo-Request':'1','Content-Type':'application/json'},
      body:JSON.stringify({blocks:blocks.value,revision})})
    if (!res.ok) throw new Error('Specification update failed')
    revision=await res.text()
    status.value='saved'
  } catch {
    status.value='specError'
  }
}
function touchDrag(i:number){
  return (e:PointerEvent)=>{
    if(e.pointerType==='mouse')return
    e.preventDefault()
    source=i
    const onMove=(ev:PointerEvent)=>ev.preventDefault()
    const onUp=(ev:PointerEvent)=>{
      window.removeEventListener('pointermove',onMove)
      window.removeEventListener('pointerup',onUp)
      window.removeEventListener('pointercancel',onUp)
      const hit=document.elementFromPoint(ev.clientX,ev.clientY)?.closest('article[data-block-index]') as HTMLElement|null
      move(source,hit?Number(hit.dataset.blockIndex):-1)
      source=-1
    }
    window.addEventListener('pointermove',onMove,{passive:false})
    window.addEventListener('pointerup',onUp)
    window.addEventListener('pointercancel',onUp)
  }
}
export function editor(){
  return h('section',[
    h('h2',t('blocks')),
    ...blocks.value.map((b:Block,i)=>{
      const name = types.has(b.type) ? t(b.type as Message) : b.type
      return h('article',{'data-block-index':String(i),onDragover:(e:Event)=>e.preventDefault(),onDrop:()=>move(source,i)},[
        h('strong',{draggable:true,style:{cursor:'grab',touchAction:'none',userSelect:'none'},onDragstart:()=>source=i,onPointerdown:touchDrag(i)},name),
        b.bind?h('select',{'aria-label':t('binding',{block:name}),value:b.bind,onChange:(e:Event)=>b.bind=(e.target as HTMLSelectElement).value},
          (['net','captured','refunded'] as const).map(key=>h('option',{value:'revenue.'+key},t(key==='refunded'?'refund':key)))):null,
        h('button',{disabled:i===0,onClick:()=>move(i,i-1)},t('moveUp')),
        h('button',{disabled:i+1===blocks.value.length,onClick:()=>move(i,i+1)},t('moveDown'))
      ])
    }),
    h('button',{onClick:save},t('saveSpec')), h('output',{role:'status'},status.value ? t(status.value) : '')
  ])
}

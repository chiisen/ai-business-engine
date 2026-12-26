import {h,ref} from 'vue'
import {blocks,type Block} from './layout'

let source=-1
const status=ref('')
const names:Record<string,string>={date_range:'日期範圍',stat_card:'統計卡片',line_chart:'每日趨勢',data_table:'訂單列表'}
function move(i:number,j:number){
  if(i<0||i===j||j<0||j>=blocks.value.length)return
  const [block]=blocks.value.splice(i,1)
  blocks.value.splice(j,0,block)
}
async function save(){
  const res=await fetch('/studio',{method:'POST',headers:{'X-Demo-Request':'1','Content-Type':'application/json'},
    body:JSON.stringify({blocks:blocks.value,revision})})
  if(res.ok){revision=await res.text();status.value='已儲存'}
  else status.value='驗證失敗或規格已更新，請重新啟動 Studio'
}
export function editor(){
  return h('section',[
    h('h2','頁面積木'),
    ...blocks.value.map((b:Block,i)=>h('article',{draggable:true,onDragstart:()=>source=i,
      onDragover:(e:Event)=>e.preventDefault(),onDrop:()=>move(source,i)},[
      h('strong',names[b.type]),
      b.bind?h('select',{'aria-label':names[b.type]+'資料',value:b.bind,onChange:(e:Event)=>b.bind=(e.target as HTMLSelectElement).value},
        ['net','captured','refunded'].map((key,j)=>h('option',{value:'revenue.'+key},['淨收款','實收','退款'][j]))):null,
      h('button',{disabled:i===0,onClick:()=>move(i,i-1)},'上移'),
      h('button',{disabled:i+1===blocks.value.length,onClick:()=>move(i,i+1)},'下移')
    ])),
    h('button',{onClick:save},'儲存規格'), h('output',status.value)
  ])
}

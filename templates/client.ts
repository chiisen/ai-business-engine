export type Order = {id:string,amount:number,status:string,created_at:string,currency:string}
export type ApiError = {error:number,reason?:string}
export async function request<T>(url:string, method='GET', amount?:number):Promise<T>{
  const response=await fetch(url,{method,headers:{'X-Demo-Request':'1','Content-Type':'application/json'},body:amount===undefined?undefined:JSON.stringify({amount})})
  const result=await response.json()
  if(!response.ok) throw result as ApiError
  return result
}

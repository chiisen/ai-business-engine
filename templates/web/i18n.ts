import {computed, ref} from 'vue'

const messages = {
  'zh-TW': {
    settings: '系統設定', back: '返回工作區', theme: '主題', language: '語言',
    system: '跟隨系統', light: '淺色', dark: '深色', savePreferencesFailed: '無法保存偏好。',
    loadPreferencesFailed: '無法讀取偏好。',
    studio: 'Studio', project: '專案', orders: '訂單管理',
    paid: '已付款', pending: '待付款', failed: '失敗', unknown: '待確認',
    partially_refunded: '部分退款', refunded: '已退款',
    refundAmount: '退款金額', confirmRefund: '訂單 {id} 確認退款 {amount} 元？',
    tradeDone: '交易已完成', tradeFailed: '交易未完成，請核對金額與權限',
    tradeUnknown: '待確認，請勿重複操作',
    checkRefund: '查詢退款結果',
    orderAmount: '訂單金額', update: '更新', createOrder: '新增訂單',
    searchPlaceholder: '搜尋訂單編號或狀態', searchOrder: '搜尋訂單', search: '搜尋',
    loading: '載入中…', orderError: '無法讀取或更新訂單。', retry: '重試', noOrders: '查無訂單',
    simulate: '模擬付款', refund: '退款', remove: '刪除', confirmRemove: '刪除此訂單？',
    prev: '上一頁', next: '下一頁', page: '第 {number} 頁',
    blocks: '頁面積木', date_range: '日期範圍', stat_card: '統計卡片',
    line_chart: '每日趨勢', data_table: '訂單列表', binding: '{block}資料',
    moveUp: '上移', moveDown: '下移', saveSpec: '儲存規格', saved: '已儲存',
    specError: '驗證失敗或規格已更新，請重新啟動 Studio',
    captured: '實收', net: '淨收款',
    reportLoading: '查詢營收中…', noEvents: '期間內無帳務事件', reportError: '營收查詢失敗',
    reportAmountLimit: '期間實收或退款超過可精確顯示的金額上限，請縮小查詢期間。',
    start: '起日', end: '迄日（不含）', queryRevenue: '查詢營收',
    exportCsv: '匯出 CSV', exportXlsx: '匯出 XLSX',
    reportExportDayLimit: '有資料的日期超過匯出上限，請縮小日期範圍。', reportExportError: '營收匯出失敗。',
    chart: '每日{metric}趨勢', daily: '每日{metric}'
  },
  en: {
    settings: 'Settings', back: 'Back to workspace', theme: 'Theme', language: 'Language',
    system: 'Follow system', light: 'Light', dark: 'Dark', savePreferencesFailed: 'Could not save preferences.',
    loadPreferencesFailed: 'Could not load preferences.',
    studio: 'Studio', project: 'Project', orders: 'Order management',
    paid: 'Paid', pending: 'Pending', failed: 'Failed', unknown: 'Unconfirmed',
    partially_refunded: 'Partially refunded', refunded: 'Refunded',
    refundAmount: 'Refund amount', confirmRefund: 'Refund {amount} TWD from order {id}?',
    tradeDone: 'Transaction completed', tradeFailed: 'Transaction failed. Check the amount and permissions.',
    tradeUnknown: 'Transaction unconfirmed. Do not submit it again.',
    checkRefund: 'Check refund status',
    orderAmount: 'Order amount', update: 'Update', createOrder: 'Create order',
    searchPlaceholder: 'Search by order ID or status', searchOrder: 'Search orders', search: 'Search',
    loading: 'Loading…', orderError: 'Could not load or update orders.', retry: 'Retry', noOrders: 'No orders found',
    simulate: 'Simulate payment', refund: 'Refund', remove: 'Delete', confirmRemove: 'Delete this order?',
    prev: 'Previous page', next: 'Next page', page: 'Page {number}',
    blocks: 'Page blocks', date_range: 'Date range', stat_card: 'Summary card',
    line_chart: 'Daily trend', data_table: 'Order list', binding: '{block} data',
    moveUp: 'Move up', moveDown: 'Move down', saveSpec: 'Save specification', saved: 'Saved',
    specError: 'Validation failed or the specification changed. Restart Studio.',
    captured: 'Captured', net: 'Net receipts',
    reportLoading: 'Loading revenue…', noEvents: 'No transactions in this period', reportError: 'Could not load revenue',
    reportAmountLimit: 'Captured payments or refunds exceed the safe amount limit. Select a shorter period.',
    start: 'Start date', end: 'End date (excluded)', queryRevenue: 'Load revenue',
    exportCsv: 'Export CSV', exportXlsx: 'Export XLSX',
    reportExportDayLimit: 'The report exceeds the export limit. Select a shorter date range.', reportExportError: 'Could not export revenue.',
    chart: 'Daily trend: {metric}', daily: 'Daily totals: {metric}'
  }
}

export type Message = keyof typeof messages['zh-TW']
const fallback = 'zh-TW'
const _checkEn: Record<Message, string> = messages.en
void _checkEn
export const languages = {'zh-TW':'繁體中文', en:'English'} as const
export const language = ref<keyof typeof languages>(fallback)
export function setLanguage(value: unknown) {
  language.value = value === 'en' ? value : fallback
  document.documentElement.lang = language.value
}
export function t(key: Message, values: Record<string,string> = {}) {
  const dictionary: Partial<Record<Message,string>> = messages[language.value]
  return (dictionary[key] || messages[fallback][key]).replace(/\{(\w+)\}/g, (token, name) =>
    Object.hasOwn(values, name) ? values[name] : token)
}

const decimal = computed(() => new Intl.NumberFormat(language.value))
const twd = computed(() => new Intl.NumberFormat(language.value, {
  style:'currency',currency:'TWD',maximumFractionDigits:0
}))
const calendar = computed(() => new Intl.DateTimeFormat(language.value, {
  timeZone:'Asia/Taipei',dateStyle:'medium'
}))
const timestamp = computed(() => new Intl.DateTimeFormat(language.value, {
  timeZone:'Asia/Taipei',dateStyle:'medium',timeStyle:'medium'
}))

export function number(value: number) {
  return decimal.value.format(value)
}
export function money(value: number) {
  return twd.value.format(value)
}
export function date(value: string, dayOnly = false) {
  const parsed = new Date(value)
  if (Number.isNaN(parsed.getTime())) return value
  return (dayOnly ? calendar.value : timestamp.value).format(parsed)
}

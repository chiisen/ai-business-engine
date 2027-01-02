import '@fontsource-variable/noto-sans-tc/index.css'
import { createApp, defineComponent, h, nextTick, ref, watchEffect } from 'vue'
import { language, t } from './i18n'
import { settings } from './settings'
import './style.css'

type EntitySpec = {
  id: string
  fields: Record<string, string>
  required?: string[]
  unique?: (string | string[])[]
  references?: Record<string, string>
  state?: { field: string; initial: string }
}
type Block = { type: string; source?: string; permission: string; bind?: string }
type Page = { id: string; title: string; blocks: Block[] }
type Report = { id: string; source: string; group_by: string; filter: { lte_utc?: boolean } }
type Rule = string | { kind: string; entities: Record<string, { id?: string; fields?: Record<string, string> }> }
type AppSpec = { project: string; entities: EntitySpec[]; pages: Page[]; reports: Report[]; rules?: Rule[] }
type RecordRow = Record<string, unknown> & { id: string }

async function call<T>(url: string, method = 'GET', body?: unknown): Promise<T> {
  const res = await fetch(url, {
    method,
    headers: { 'Content-Type': 'application/json', 'X-Demo-Request': '1' },
    body: body === undefined ? undefined : JSON.stringify(body)
  })
  if (!res.ok) throw new Error(String(res.status))
  return res.json()
}

const isRequired = (entity: EntitySpec, key: string) =>
  ['id', 'tenant_id', 'owner_id'].includes(key) ||
  (entity.required ? entity.required.includes(key) : true)

createApp({
  setup() {
    const renderSettings = settings()
    const showingSettings = ref(false)
    const heading = ref<HTMLElement>()
    const settingsBtn = ref<HTMLButtonElement>()
    const spec = ref<AppSpec>({ project: '', entities: [], pages: [], reports: [] })
    const permissions = ref<string[]>([])
    const route = ref(location.hash.slice(1))
    const ready = ref(false)
    const failed = ref(false)
    const label = (zh: string, en: string) => (language.value === 'en' ? en : zh)
    const reportFor = (block: Block) => spec.value.reports.find(r => r.id + '.count' === block.bind)
    const visible = (page: Page) => page.blocks.filter(block => {
      if (!permissions.value.includes(block.permission)) return false
      if (block.type === 'data_table') return block.source === block.permission
      const report = reportFor(block)
      return block.type === 'stat_card' && report && permissions.value.includes(report.source)
    })
    const pages = () => spec.value.pages.filter(page => visible(page).length)
    const selected = () => route.value ? pages().find(p => p.id === route.value) : pages()[0]
    const title = () => showingSettings.value ? t('settings') :
      selected()?.title || spec.value.project || label('資料管理', 'Data manager')
    watchEffect(() => { document.title = title() })
    window.addEventListener('hashchange', async () => {
      route.value = location.hash.slice(1)
      showingSettings.value = false
      await nextTick()
      heading.value?.focus()
    })
    async function init() {
      try {
        spec.value = await call<AppSpec>('/spec')
        permissions.value = await call<string[]>('/permissions')
        ready.value = true
      } catch {
        failed.value = true
      }
    }
    void init()

    async function openSettings(show: boolean) {
      showingSettings.value = show
      await nextTick()
      if (show) heading.value?.focus()
      else settingsBtn.value?.focus()
    }

    return () => {
      const selectedPage = selected()
      return [
        h('header', [
          h('div', [
            h('small', spec.value.project),
            h('h1', { ref: heading, tabindex: -1 }, title())
          ]),
          showingSettings.value
            ? h('button', { type: 'button', onClick: () => openSettings(false) }, t('back'))
            : h('button', { type: 'button', ref: settingsBtn, onClick: () => openSettings(true) }, t('settings'))
        ]),
        showingSettings.value ? renderSettings() : null,
        h('div', { hidden: showingSettings.value, class: 'entity-pages' }, [
          h('nav', { 'aria-label': label('頁面', 'Pages') }, pages().map(p =>
            h('a', { href: '#' + p.id, 'aria-current': selectedPage === p ? 'page' : undefined }, p.title))),
          failed.value ? h('p', { role: 'alert' }, label('無法讀取頁面。', 'Could not load pages.'))
            : !ready.value ? h('p', { role: 'status' }, t('loading'))
            : !selectedPage ? h('p', { role: 'alert' }, label('頁面不存在或無權檢視。', 'Page unavailable.'))
            : visible(selectedPage).map((block, index) => {
              const key = selectedPage.id + ':' + index
              const report = reportFor(block)
              if (report) return h(ReportCard, { key, report })
              const entity = spec.value.entities.find(e => e.id + '.list' === block.source)
              return entity && h(EntityTable, {
                key, entity, permissions: permissions.value, rules: spec.value.rules ?? []
              })
            })
        ])
      ]
    }
  }
}).mount('#app')

const ReportCard = defineComponent({
  props: { report: { type: Object as () => Report, required: true } },
  setup({ report }) {
    const at = ref(new Date().toISOString().slice(0, 19))
    const group = ref('')
    const count = ref<number>()
    const busy = ref(false)
    const label = (zh: string, en: string) => language.value === 'en' ? en : zh
    async function load() {
      if (busy.value) return
      busy.value = true
      count.value = undefined
      try {
        const params = new URLSearchParams()
        if (group.value) params.set('group', group.value)
        if (report.filter.lte_utc) {
          // 使用者輸入的是 UTC，不能依瀏覽器所在時區換算。
          params.set('at', at.value + (at.value.length === 16 ? ':00Z' : 'Z'))
        }
        const data = await call<{count: number}>(`/reports/${report.id}?${params}`)
        count.value = data.count
      } catch {
        count.value = undefined
      } finally {
        busy.value = false
      }
    }
    void load()
    return () => h('section', { 'data-report': report.id }, [
      h('form', { onSubmit: (event: Event) => { event.preventDefault(); void load() } }, [
        h('label', [report.group_by, h('input', { value: group.value,
          onInput: (event: Event) => (group.value = (event.target as HTMLInputElement).value) })]),
        report.filter.lte_utc ? h('label', [label('截止時間', 'Cutoff') + ' (UTC)',
          h('input', { type: 'datetime-local', step: 1, required: true, value: at.value,
            onInput: (event: Event) => (at.value = (event.target as HTMLInputElement).value) })]) : null,
        h('button', { disabled: busy.value }, t('search'))
      ]),
      busy.value ? h('p', {role:'status'}, t('loading'))
        : count.value === undefined ? h('p', {role:'alert'}, label('查詢失敗', 'Query failed'))
        : h('output', { 'aria-label': label('筆數', 'Count') }, String(count.value))
    ])
  }
})

// 每個積木各自持有查詢和表單，切換偏好設定時保留元件。
const EntityTable = defineComponent({
  props: {
    entity: { type: Object as () => EntitySpec, required: true },
    rules: { type: Array as () => Rule[], required: true },
    permissions: { type: Array as () => string[], required: true }
  },
  setup(props) {
    const rows = ref<RecordRow[]>([])
    const query = ref('')
    const page = ref(1)
    const more = ref(false)
    const busy = ref(true)
    const status = ref('')
    const editingId = ref('')
    const draft = ref<Record<string, string | boolean>>({})
    let original: Record<string, string | boolean> = {}

    const label = (zh: string, en: string) => (language.value === 'en' ? en : zh)
    const current = () => props.entity
    const can = (op: string) => props.permissions.includes(`${props.entity.id}.${op}`)
    const editableFields = () => {
      const e = current()
      if (!e) return []
      return Object.entries(e.fields).filter(([k]) => !['id', 'tenant_id', 'owner_id'].includes(k))
    }

    function resetDraft() {
      editingId.value = ''
      const next: Record<string, string | boolean> = {}
      for (const [k, ty] of editableFields()) {
        next[k] = ty === 'boolean' ? false : ''
      }
      const state = current()?.state
      if (state) next[state.field] = state.initial
      draft.value = next
    }

    async function load(target = 1) {
      busy.value = true
      status.value = ''
      try {
        if (!can('list')) {
          rows.value = []
          return
        }
        const data = await call<{ items: RecordRow[]; more: boolean }>(
          `/entities/${encodeURIComponent(props.entity.id)}?page=${target}&q=${encodeURIComponent(query.value)}`
        )
        rows.value = data.items
        more.value = data.more
        page.value = target
      } catch {
        rows.value = []
        more.value = false
        status.value = label('無法讀取資料。', 'Could not load records.')
      } finally {
        busy.value = false
      }
    }
    resetDraft()
    void load(1)

    async function submit() {
      const e = current()
      if (!e) return
      const payload: Record<string, unknown> = editingId.value ? {} : { id: crypto.randomUUID() }
      for (const [k, ty] of editableFields()) {
        const val = draft.value[k]
        // 遮罩後的聯絡資訊和未顯示的欄位都不能隨其他修改寫回。
        if (editingId.value && val === original[k]) continue
        if (ty === 'boolean') {
          payload[k] = Boolean(val)
        } else if (val === '' || val === undefined) {
          if (isRequired(e, k)) {
            status.value = label(`請填寫必填欄位：${k}`, `Required field missing: ${k}`)
            return
          }
          payload[k] = null
        } else if (ty === 'integer' || ty === 'money') {
          const n = Number(val)
          if (!Number.isSafeInteger(n) || (ty === 'money' && n < 0)) {
            status.value = label(`欄位 ${k} 數值無效。`, `Invalid number for ${k}.`)
            return
          }
          payload[k] = n
        } else {
          payload[k] = String(val)
        }
      }
      if (!Object.keys(payload).length) return
      try {
        const base = `/entities/${encodeURIComponent(e.id)}`
        if (editingId.value) {
          await call(`${base}/${encodeURIComponent(editingId.value)}`, 'PUT', payload)
        } else {
          await call(base, 'POST', payload)
        }
        resetDraft()
        await load(editingId.value ? page.value : 1)
      } catch (err) {
        status.value =
          err instanceof Error && err.message === '409'
            ? label('資料重複，請檢查唯一欄位。', 'Duplicate value for a unique field.')
            : label('儲存失敗，請確認欄位格式與權限。', 'Save failed. Check field values and permissions.')
      }
    }

    function startEdit(row: RecordRow) {
      editingId.value = row.id
      const next: Record<string, string | boolean> = {}
      for (const [k, ty] of editableFields()) {
        next[k] = ty === 'boolean' ? Boolean(row[k]) : row[k] == null ? '' : String(row[k])
      }
      original = { ...next }
      draft.value = next
    }

    async function remove(row: RecordRow) {
      if (!confirm(label('確定刪除此筆資料？', 'Delete this record?'))) return
      try {
        await call(`/entities/${encodeURIComponent(props.entity.id)}/${encodeURIComponent(row.id)}`, 'DELETE')
        await load(page.value)
      } catch {
        status.value = label('刪除失敗。', 'Delete failed.')
      }
    }

    return () => h('div', { 'data-entity': props.entity.id }, [
        h('h2', props.entity.id),
        status.value ? h('p', { role: 'alert' }, status.value) : null,
        current() && (can('create') || (editingId.value && can('update')))
          ? h('section', [
              h(
                'form',
                {
                  onSubmit: (ev: Event) => {
                    ev.preventDefault()
                    void submit()
                  }
                },
                [
                  ...editableFields().map(([k, ty]) => {
                    const req = isRequired(current()!, k)
                    if (ty === 'boolean') {
                      return h('label', [
                        h('input', {
                          type: 'checkbox',
                          checked: Boolean(draft.value[k]),
                          onChange: (ev: Event) =>
                            (draft.value[k] = (ev.target as HTMLInputElement).checked)
                        }),
                        ' ',
                        k
                      ])
                    }
                    return h('label', [
                      k,
                      h('input', {
                        type: ty === 'integer' || ty === 'money' ? 'number' : 'text',
                        min: ty === 'money' ? 0 : undefined,
                        step: ty === 'integer' || ty === 'money' ? 1 : undefined,
                        required: req,
                        readOnly: !!editingId.value && props.rules.some(rule => {
                          const kind = typeof rule === 'string' ? rule : rule.kind
                          const product = typeof rule === 'string' ? undefined : rule.entities.products
                          return (kind === 'stock_movements' || kind === 'sales_posting')
                            && current().id === (product?.id ?? 'products') && k === (product?.fields?.stock ?? 'stock')
                        }),
                        value: String(draft.value[k] ?? ''),
                        onInput: (ev: Event) =>
                          (draft.value[k] = (ev.target as HTMLInputElement).value)
                      })
                    ])
                  }),
                  h('button', editingId.value ? t('update') : label('新增', 'Create')),
                  editingId.value
                    ? h('button', { type: 'button', onClick: resetDraft }, label('取消', 'Cancel'))
                    : null
                ]
              )
            ])
          : null,
        h('section', [
          h(
            'form',
            {
              role: 'search',
              onSubmit: (ev: Event) => {
                ev.preventDefault()
                void load(1)
              }
            },
            [
              h('input', {
                type: 'search',
                value: query.value,
                placeholder: label('搜尋文字欄位', 'Search text fields'),
                onInput: (ev: Event) => (query.value = (ev.target as HTMLInputElement).value)
              }),
              h('button', { disabled: busy.value }, t('search'))
            ]
          ),
          busy.value
            ? h('p', { role: 'status' }, t('loading'))
            : status.value && !rows.value.length ? null
            : !rows.value.length
              ? h('p', { role: 'status' }, label('查無資料', 'No records found'))
              : h(
                  'div',
                  rows.value.map(row =>
                    h('article', { key: row.id }, [
                      h('div', [
                        h('strong', row.id),
                        ...editableFields().map(([k]) => h('time', `${k}: ${row[k] ?? ''}`))
                      ]),
                      can('update')
                        ? h('button', { type: 'button', onClick: () => startEdit(row) }, t('update'))
                        : null,
                      can('delete')
                        ? h('button', { type: 'button', onClick: () => remove(row) }, t('remove'))
                        : null
                    ])
                  )
                ),
          h('nav', [
            h(
              'button',
              { type: 'button', disabled: busy.value || page.value === 1, onClick: () => load(page.value - 1) },
              t('prev')
            ),
            h('span', t('page', { number: String(page.value) })),
            h(
              'button',
              { type: 'button', disabled: busy.value || !more.value, onClick: () => load(page.value + 1) },
              t('next')
            )
          ])
        ])
      ])
  }
})

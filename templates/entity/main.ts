import '@fontsource-variable/noto-sans-tc/index.css'
import { createApp, h, nextTick, ref, watchEffect } from 'vue'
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
type AppSpec = { project: string; entities: EntitySpec[] }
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
    const spec = ref<AppSpec>({ project: '', entities: [] })
    const permissions = ref<string[]>([])
    const active = ref('')
    const rows = ref<RecordRow[]>([])
    const query = ref('')
    const page = ref(1)
    const more = ref(false)
    const busy = ref(true)
    const status = ref('')
    const editingId = ref('')
    const draft = ref<Record<string, string | boolean>>({})

    const label = (zh: string, en: string) => (language.value === 'en' ? en : zh)
    const current = () => spec.value.entities.find(e => e.id === active.value)
    const can = (op: string) => permissions.value.includes(`${active.value}.${op}`)
    const editableFields = () => {
      const e = current()
      if (!e) return []
      return Object.entries(e.fields).filter(([k]) => !['id', 'tenant_id', 'owner_id'].includes(k))
    }
    const title = () =>
      showingSettings.value ? t('settings') : spec.value.project || label('資料管理', 'Data manager')
    watchEffect(() => {
      document.title = title()
    })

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
        if (!spec.value.entities.length) {
          spec.value = await call<AppSpec>('/spec')
          permissions.value = await call<string[]>('/permissions')
          const first = spec.value.entities.find(e => permissions.value.includes(`${e.id}.list`))
          active.value = first?.id || spec.value.entities[0]?.id || ''
          resetDraft()
        }
        if (!active.value || !can('list')) {
          rows.value = []
          return
        }
        const data = await call<{ items: RecordRow[]; more: boolean }>(
          `/entities/${encodeURIComponent(active.value)}?page=${target}&q=${encodeURIComponent(query.value)}`
        )
        rows.value = data.items
        more.value = data.more
        page.value = target
      } catch {
        status.value = label('無法讀取資料。', 'Could not load records.')
      } finally {
        busy.value = false
      }
    }
    void load(1)

    async function submit() {
      const e = current()
      if (!e) return
      const payload: Record<string, unknown> = editingId.value ? {} : { id: crypto.randomUUID() }
      for (const [k, ty] of editableFields()) {
        const val = draft.value[k]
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
      draft.value = next
    }

    async function remove(row: RecordRow) {
      if (!confirm(label('確定刪除此筆資料？', 'Delete this record?'))) return
      try {
        await call(`/entities/${encodeURIComponent(active.value)}/${encodeURIComponent(row.id)}`, 'DELETE')
        await load(page.value)
      } catch {
        status.value = label('刪除失敗。', 'Delete failed.')
      }
    }

    async function openSettings(show: boolean) {
      showingSettings.value = show
      await nextTick()
      if (show) heading.value?.focus()
      else settingsBtn.value?.focus()
    }

    return () => [
      h('header', [
        h('div', [
          h('small', 'BUSINESS ENGINE'),
          h('h1', { ref: heading, tabindex: -1 }, title())
        ]),
        showingSettings.value
          ? h('button', { type: 'button', onClick: () => openSettings(false) }, t('back'))
          : h('button', { type: 'button', ref: settingsBtn, onClick: () => openSettings(true) }, t('settings'))
      ]),
      showingSettings.value ? renderSettings() : null,
      h('div', { hidden: showingSettings.value }, [
        h(
          'nav',
          { 'aria-label': label('資料實體', 'Entities') },
          spec.value.entities.map(e =>
            h(
              'button',
              {
                type: 'button',
                'aria-current': active.value === e.id ? 'page' : 'false',
                onClick: () => {
                  active.value = e.id
                  query.value = ''
                  resetDraft()
                  void load(1)
                }
              },
              e.id
            )
          )
        ),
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
    ]
  }
}).mount('#app')

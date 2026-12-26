import {h, onUnmounted, ref, watchEffect} from 'vue'
import {language, languages, setLanguage, t, type Message} from './i18n'

const themes = ['system','light','dark'] as const
type Theme = typeof themes[number]
function parseTheme(value:unknown):Theme {
  return value === 'light' || value === 'dark' ? value : 'system'
}

export function settings() {
  const system = matchMedia('(prefers-color-scheme: dark)')
  const theme = ref<Theme>('system')
  const status = ref<Message>()
  const ready = ref(false)
  const paint = () => {
    document.documentElement.dataset.theme = theme.value === 'system'
      ? (system.matches ? 'dark' : 'light')
      : theme.value
  }
  watchEffect(paint)
  system.addEventListener('change',paint)
  onUnmounted(() => system.removeEventListener('change',paint))

  let pending = Promise.resolve()
  function save(field: 'theme' | 'language', value: string) {
    pending = pending.then(async () => {
      try {
        const response = await fetch('/preferences', {
          method:'POST',
          headers:{'Content-Type':'application/json','X-Demo-Request':'1'},
          body:JSON.stringify({field,value})
        })
        if (!response.ok) throw new Error('Preferences update failed')
        status.value = undefined
      } catch {
        status.value = 'savePreferencesFailed'
      }
    })
  }

  async function load() {
    try {
      const response = await fetch('/preferences')
      if (!response.ok) throw new Error('Preferences unavailable')
      const stored = await response.json()
      theme.value = parseTheme(stored.theme)
      setLanguage(stored.language)
      if (stored.theme === undefined) {
        // Preserve #25's browser preference when upgrading on the same origin.
        let previous: string | null = null
        try { previous = localStorage.getItem('theme') } catch { /* storage disabled */ }
        if (previous && themes.some(value => value === previous)) {
          theme.value = parseTheme(previous)
          save('theme',theme.value)
        }
      }
    } catch {
      status.value = 'loadPreferencesFailed'
    } finally {
      ready.value = true
    }
  }
  void load()

  return () => h('section',{class:'settings'},[
    h('label',[t('theme'),h('select',{
      disabled:!ready.value,
      value:theme.value,
      onChange:(event:Event) => {
        theme.value = parseTheme((event.target as HTMLSelectElement).value)
        save('theme',theme.value)
      }
    }, themes.map(value => h('option',{value},t(value))))]),
    h('label',[t('language'),h('select',{
      disabled:!ready.value,
      value:language.value,
      onChange:(event:Event) => {
        setLanguage((event.target as HTMLSelectElement).value)
        save('language',language.value)
      }
    }, Object.entries(languages).map(([value,label]) => h('option',{value,lang:value},label)))]),
    h('output',{role:'status'},status.value ? t(status.value) : '')
  ])
}

import en from './en.ts';
import es from './es.ts';

export type Lang = 'en' | 'es';
export type Key = keyof typeof es;
export const dicts: Record<Lang, Record<Key, string>> = { en, es };
const STORE = 'nidal.lang';

/** Elección guardada; si no hay, español solo si el navegador está en español. */
export function detect(saved: string | null, browser: readonly string[]): Lang {
	if (saved === 'en' || saved === 'es') return saved;
	return browser[0]?.toLowerCase().startsWith('es') ? 'es' : 'en';
}

const ls = globalThis.localStorage;
export const i18n = $state({ lang: detect(ls?.getItem(STORE) ?? null, globalThis.navigator?.languages ?? []) });
if (globalThis.document) document.documentElement.lang = i18n.lang;

export function setLang(lang: Lang) {
	i18n.lang = lang;
	ls?.setItem(STORE, lang);
	if (globalThis.document) document.documentElement.lang = lang;
}

/** Texto de `key` en el idioma activo; `{nombre}` se sustituye por `vars.nombre`. */
export function t(key: Key, vars: Record<string, string | number | null | undefined> = {}): string {
	return dicts[i18n.lang][key].replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k] ?? '') : m));
}

// Los mensajes que escribe el servidor, en el idioma de quien mira (docs/fase69-plan.md). Llegan y se
// guardan en español; `messages.json` es su inglés, con los mismos huecos que en el código de Rust, y
// `nidal_common::english` hace lo mismo en la terminal y en los avisos.
import { i18n } from './index.svelte.ts';
import catalog from './messages.json';

interface Template {
	size: number;
	match: RegExp;
	holes: string[];
	en: string;
}

// Un hueco, o una llave escrita dos veces, que es una llave de verdad.
const HOLE = /\{\{|\}\}|\{([^{}]*)\}/g;
const plain = (s: string) => s.replace(HOLE, (m, hole) => (hole === undefined ? m[0] : ''));

let templates: Template[] | undefined;
/** De la que más texto fijo tiene a la que menos: «la imagen {} ya existe» va antes que «{} ya existe». */
function load(): Template[] {
	return Object.entries(catalog as Record<string, string>)
		.map(([es, en]) => {
			const holes: string[] = [];
			let re = '';
			let at = 0;
			const fixed = (s: string) => s.replace(/[\\^$.*+?()[\]{}|/]/g, '\\$&');
			for (const m of es.matchAll(HOLE)) {
				re += fixed(es.slice(at, m.index)) + (m[1] === undefined ? fixed(m[0][0]) : '([^]*?)');
				if (m[1] !== undefined) holes.push(m[1]);
				at = m.index + m[0].length;
			}
			return { size: plain(es).length, match: new RegExp(`^${re}${fixed(es.slice(at))}$`), holes, en };
		})
		.sort((a, b) => b.size - a.size);
}

function known(s: string): string | undefined {
	templates ??= load();
	for (const { match, holes, en } of templates) {
		const m = match.exec(s);
		if (!m) continue;
		const values: Record<string, string[]> = {};
		holes.forEach((h, i) => (values[h] ??= []).push(english(m[i + 1])));
		return en.replace(HOLE, (x, h) => (h === undefined ? x[0] : (values[h]?.shift() ?? '')));
	}
}

const cache = new Map<string, string>();

/** `s` en inglés; lo que no está en el catálogo (un nombre, lo que escribe otro programa) se queda como viene. */
export function english(s: string): string {
	let en = cache.get(s);
	if (en === undefined) {
		en = known(s) ?? chain(s);
		if (cache.size > 2000) cache.clear();
		cache.set(s, en);
	}
	return en;
}

/** Un error con sus causas: «no se pudo arrancar la instancia: QEMU no respondió». */
function chain(s: string): string {
	for (let i = s.indexOf(': '); i >= 0; i = s.indexOf(': ', i + 1)) {
		const tail = s.slice(i + 2);
		const [head, rest] = [known(s.slice(0, i)), english(tail)];
		if (head !== undefined || rest !== tail) return `${head ?? s.slice(0, i)}: ${rest}`;
	}
	return s;
}

/** Un texto del servidor en el idioma activo; con varias líneas, cada una por su lado. */
export function tr(s: string): string {
	return i18n.lang === 'es' ? s : s.split('\n').map(english).join('\n');
}

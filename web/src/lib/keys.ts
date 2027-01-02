/** Una tecla física (`code` de los eventos del navegador), que es lo que recibe la VM, y el símbolo que da. */
export interface KeyStroke {
	keysym: number;
	code: string;
	shift?: boolean;
	altgr?: boolean;
}

const SHIFT: KeyStroke = { keysym: 0xffe1, code: 'ShiftLeft' };
const CTRL: KeyStroke = { keysym: 0xffe3, code: 'ControlLeft' };
const ALT: KeyStroke = { keysym: 0xffe9, code: 'AltLeft' };
const ALTGR: KeyStroke = { keysym: 0xfe03, code: 'AltRight' };
const SPACE: KeyStroke = { keysym: 0x20, code: 'Space' };
const SUPER: KeyStroke = { keysym: 0xffeb, code: 'MetaLeft' };
const TAB: KeyStroke = { keysym: 0xff09, code: 'Tab' };
const ESC: KeyStroke = { keysym: 0xff1b, code: 'Escape' };
const ENTER: KeyStroke = { keysym: 0xff0d, code: 'Enter' };
const F = (n: number): KeyStroke => ({ keysym: 0xffbd + n, code: `F${n}` });

/** Teclas que el navegador o el sistema de quien mira se quedan para sí. Se pulsan en orden y se sueltan al revés. */
export const COMBOS: Record<string, KeyStroke[]> = {
	Esc: [ESC],
	Tab: [TAB],
	Windows: [SUPER],
	'Alt+Tab': [ALT, TAB],
	'Alt+F4': [ALT, F(4)],
	'Ctrl+Esc': [CTRL, ESC],
	'Ctrl+Shift+Esc': [CTRL, SHIFT, ESC],
	'Windows+R': [SUPER, { keysym: 0x72, code: 'KeyR' }],
	'Windows+L': [SUPER, { keysym: 0x6c, code: 'KeyL' }],
	...Object.fromEntries([1, 2, 3, 4, 5, 6, 7].map((n) => [`Ctrl+Alt+F${n}`, [CTRL, ALT, F(n)]]))
};

const letters = (s: string) => [...s].map((c) => `Key${c.toUpperCase()}`);
/** Las teclas que escriben, fila a fila; `IntlBackslash` es la de al lado de la Z, que EE. UU. no tiene. */
const CODES = [
	...['Backquote', ...[...'1234567890'].map((c) => `Digit${c}`), 'Minus', 'Equal'],
	...[...letters('qwertyuiop'), 'BracketLeft', 'BracketRight', 'Backslash'],
	...[...letters('asdfghjkl'), 'Semicolon', 'Quote'],
	...['IntlBackslash', ...letters('zxcvbnm'), 'Comma', 'Period', 'Slash']
];

export const LAYOUTS = ['us', 'es', 'latam'] as const;
export type Layout = (typeof LAYOUTS)[number];

// Lo que da cada tecla de CODES sola, con mayúsculas y con AltGr; un espacio, nada que valga. Los acentos sueltos
// (U+0300 grave, 0301 agudo, 0302 circunflejo, 0308 diéresis) son teclas muertas. Salen de las tablas de Windows
// (kbdsp.dll, kbdla.dll) y de xkb (es, latam); de AltGr, solo lo que es igual en los dos.
const TABLES: Record<Layout, [string, string, string]> = {
	us: ['`1234567890-=qwertyuiop[]\\asdfghjkl;\' zxcvbnm,./', '~!@#$%^&*()_+QWERTYUIOP{}|ASDFGHJKL:" ZXCVBNM<>?', ''],
	es: [
		"º1234567890'¡" + 'qwertyuiop\u0300+ç' + 'asdfghjklñ\u0301' + '<zxcvbnm,.-',
		'ª!"·$%&/()=?¿' + 'QWERTYUIOP\u0302*Ç' + 'ASDFGHJKLÑ\u0308' + '>ZXCVBNM;:_',
		'\\|@#~ ¬      ' + '  €       []}' + '          {'
	],
	latam: [
		"|1234567890'¿" + 'qwertyuiop\u0301+}' + 'asdfghjklñ{' + '<zxcvbnm,.-',
		'°!"#$%&/()=?¡' + 'QWERTYUIOP\u0308*]' + 'ASDFGHJKLÑ[' + '>ZXCVBNM;:_',
		'¬          \\ ' + '@          ~\u0300' + '          \u0302'
	]
};
/** Símbolos que salen de una tecla muerta y un espacio. */
const DEAD: Record<string, string> = { '`': '\u0300', '^': '\u0302' };

/**
 * Las teclas que escriben `text` en una VM con ese teclado; `missing`, los caracteres que no tiene.
 * `windows`: la «~» de España es ahí una tecla muerta (en Linux no) y necesita un espacio detrás.
 */
export function typeKeys(text: string, layout: Layout = 'us', windows = false): { keys: KeyStroke[]; missing: string[] } {
	const keys: KeyStroke[] = [];
	const missing = new Set<string>();
	const find = (c: string): KeyStroke | undefined => {
		const level = TABLES[layout].findIndex((row) => row.includes(c));
		if (level >= 0) return { keysym: c.charCodeAt(0), code: CODES[TABLES[layout][level].indexOf(c)], shift: level === 1, altgr: level === 2 };
	};
	const write = (c: string): (KeyStroke | undefined)[] => {
		if (c === '\n') return [ENTER];
		if (c === '\t') return [TAB];
		if (c === ' ') return [SPACE];
		if (/\p{M}/u.test(c)) return [undefined];
		const key = find(c);
		if (key) return c === '~' && layout === 'es' && windows ? [key, SPACE] : [key];
		if (DEAD[c]) return [find(DEAD[c]), SPACE];
		// Una vocal acentuada: la tecla del acento y luego la letra.
		const [letter, accent, more] = c.normalize('NFD');
		return accent && !more && /[aeiou]/i.test(letter) ? [find(accent), find(letter)] : [undefined];
	};
	for (const c of text.replace(/\r\n?/g, '\n').normalize('NFC')) {
		const all = write(c);
		const ks = all.filter((k) => k !== undefined);
		if (ks.length === all.length) keys.push(...ks);
		else missing.add(c);
	}
	return { keys, missing: [...missing] };
}

const KEY = 'nidal.keyboard';
/** El teclado de la VM que se eligió la última vez en este navegador. */
export const loadLayout = (): Layout => LAYOUTS.find((l) => l === globalThis.localStorage?.getItem(KEY)) ?? 'us';
export const saveLayout = (l: Layout) => localStorage.setItem(KEY, l);

type Send = (keysym: number, code: string, down: boolean) => void;

/** Pulsa las teclas en orden y las suelta al revés. */
export function press(send: Send, keys: KeyStroke[]) {
	for (const k of keys) send(k.keysym, k.code, true);
	for (const k of [...keys].reverse()) send(k.keysym, k.code, false);
}

/** Lo mismo con una de `typeKeys`, que puede llevar mayúsculas o AltGr. */
export const stroke = (send: Send, k: KeyStroke) => press(send, [...(k.shift ? [SHIFT] : []), ...(k.altgr ? [ALTGR] : []), k]);

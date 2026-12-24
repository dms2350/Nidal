/** Una tecla física (`code` de los eventos del navegador) y el símbolo que da en un teclado de EE. UU. */
export interface KeyStroke {
	keysym: number;
	code: string;
	shift?: boolean;
}

const SHIFT: KeyStroke = { keysym: 0xffe1, code: 'ShiftLeft' };
const CTRL: KeyStroke = { keysym: 0xffe3, code: 'ControlLeft' };
const ALT: KeyStroke = { keysym: 0xffe9, code: 'AltLeft' };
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
// Cada fila: lo que da la tecla sola, lo que da con mayúsculas y qué teclas son.
const ROWS: [string, string, string[]][] = [
	['`1234567890-=', '~!@#$%^&*()_+', ['Backquote', ...[...'1234567890'].map((c) => `Digit${c}`), 'Minus', 'Equal']],
	['qwertyuiop[]\\', 'QWERTYUIOP{}|', [...letters('qwertyuiop'), 'BracketLeft', 'BracketRight', 'Backslash']],
	["asdfghjkl;'", 'ASDFGHJKL:"', [...letters('asdfghjkl'), 'Semicolon', 'Quote']],
	['zxcvbnm,./', 'ZXCVBNM<>?', [...letters('zxcvbnm'), 'Comma', 'Period', 'Slash']],
	[' ', ' ', ['Space']]
];

/** Las teclas que escriben `text`; `missing`, los caracteres que ese teclado no tiene. */
export function typeKeys(text: string): { keys: KeyStroke[]; missing: string[] } {
	const keys: KeyStroke[] = [];
	const missing = new Set<string>();
	for (const c of text.replace(/\r\n?/g, '\n')) {
		if (c === '\n') keys.push(ENTER);
		else if (c === '\t') keys.push(TAB);
		else {
			const row = ROWS.find(([low, up]) => low.includes(c) || up.includes(c));
			if (!row) {
				missing.add(c);
				continue;
			}
			const shift = !row[0].includes(c);
			keys.push({ keysym: c.charCodeAt(0), code: row[2][row[shift ? 1 : 0].indexOf(c)], shift });
		}
	}
	return { keys, missing: [...missing] };
}

type Send = (keysym: number, code: string, down: boolean) => void;

/** Pulsa las teclas en orden y las suelta al revés. */
export function press(send: Send, keys: KeyStroke[]) {
	for (const k of keys) send(k.keysym, k.code, true);
	for (const k of [...keys].reverse()) send(k.keysym, k.code, false);
}

/** Lo mismo con una de `typeKeys`, que puede llevar mayúsculas. */
export const stroke = (send: Send, k: KeyStroke) => press(send, k.shift ? [SHIFT, k] : [k]);

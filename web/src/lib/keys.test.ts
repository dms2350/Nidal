import { expect, test, vi } from 'vitest';
import { COMBOS, LAYOUTS, loadLayout, press, saveLayout, stroke, typeKeys, type Layout } from './keys.ts';

test('escribe con las teclas de un teclado de EE. UU.', () => {
	const { keys, missing } = typeKeys('aZ1|\n');
	expect(keys.map((k) => [k.code, !!k.shift])).toEqual([
		['KeyA', false],
		['KeyZ', true],
		['Digit1', false],
		['Backslash', true],
		['Enter', false]
	]);
	expect(missing).toEqual([]);
	expect(typeKeys('ñoño').missing).toEqual(['ñ']);
});

test('todo el ASCII visible tiene su tecla', () => {
	const ascii = Array.from({ length: 95 }, (_, i) => String.fromCharCode(32 + i)).join('');
	for (const layout of LAYOUTS) {
		const { keys, missing } = typeKeys(ascii, layout);
		expect(missing, layout).toEqual([]);
		expect(keys.every((k) => k.code)).toBe(true);
	}
});

/** Las teclas de `text`, como `AltGr+Digit2`. */
const typed = (text: string, layout: Layout, windows = false) =>
	typeKeys(text, layout, windows).keys.map((k) => (k.shift ? 'Shift+' : '') + (k.altgr ? 'AltGr+' : '') + k.code);

test('cada símbolo, en su tecla de cada teclado', () => {
	const symbols: Record<Layout, Record<string, string>> = {
		us: { '/': 'Slash', '-': 'Minus', '&': 'Shift+Digit7', '@': 'Shift+Digit2', '\\': 'Backslash', '|': 'Shift+Backslash', '<': 'Shift+Comma', '~': 'Shift+Backquote', '^': 'Shift+Digit6' },
		es: {
			'/': 'Shift+Digit7', '-': 'Slash', '&': 'Shift+Digit6', '@': 'AltGr+Digit2', '#': 'AltGr+Digit3', '\\': 'AltGr+Backquote', '|': 'AltGr+Digit1', '~': 'AltGr+Digit4', '€': 'AltGr+KeyE',
			'<': 'IntlBackslash', '>': 'Shift+IntlBackslash', '[': 'AltGr+BracketLeft', ']': 'AltGr+BracketRight', '{': 'AltGr+Quote', '}': 'AltGr+Backslash', "'": 'Minus', '?': 'Shift+Minus',
			'¿': 'Shift+Equal', '+': 'BracketRight', '*': 'Shift+BracketRight', ':': 'Shift+Period', ';': 'Shift+Comma', _: 'Shift+Slash', '=': 'Shift+Digit0', '"': 'Shift+Digit2', ñ: 'Semicolon', ç: 'Backslash'
		},
		latam: {
			'/': 'Shift+Digit7', '-': 'Slash', '&': 'Shift+Digit6', '@': 'AltGr+KeyQ', '#': 'Shift+Digit3', '\\': 'AltGr+Minus', '|': 'Backquote', '~': 'AltGr+BracketRight',
			'<': 'IntlBackslash', '>': 'Shift+IntlBackslash', '[': 'Shift+Quote', ']': 'Shift+Backslash', '{': 'Quote', '}': 'Backslash', "'": 'Minus', '?': 'Shift+Minus',
			'¿': 'Equal', '+': 'BracketRight', '*': 'Shift+BracketRight', ':': 'Shift+Period', ';': 'Shift+Comma', _: 'Shift+Slash', '=': 'Shift+Digit0', '"': 'Shift+Digit2', ñ: 'Semicolon'
		}
	};
	for (const layout of LAYOUTS) for (const [c, key] of Object.entries(symbols[layout])) expect(typed(c, layout), `${layout} ${c}`).toEqual([key]);
});

test('las teclas muertas: acentos, y un espacio detrás del símbolo suelto', () => {
	expect(typed('áÜ^`', 'es')).toEqual(['Quote', 'KeyA', 'Shift+Quote', 'Shift+KeyU', 'Shift+BracketLeft', 'Space', 'BracketLeft', 'Space']);
	expect(typed('áÜ^`', 'latam')).toEqual(['BracketLeft', 'KeyA', 'Shift+BracketLeft', 'Shift+KeyU', 'AltGr+Quote', 'Space', 'AltGr+Backslash', 'Space']);
	// Escrita con la letra y el acento por separado, es la misma.
	expect(typed('a\u0301', 'es')).toEqual(['Quote', 'KeyA']);
	// En el teclado de España, «~» es una tecla muerta en Windows y no en Linux.
	expect(typed('~/', 'es')).toEqual(['AltGr+Digit4', 'Shift+Digit7']);
	expect(typed('~/', 'es', true)).toEqual(['AltGr+Digit4', 'Space', 'Shift+Digit7']);
	expect(typed('~/', 'latam', true)).toEqual(['AltGr+BracketRight', 'Shift+Digit7']);
});

test('avisa de lo que el teclado no tiene', () => {
	expect(typeKeys('a€ñçã漢\u0301', 'us').missing).toEqual(['€', 'ñ', 'ç', 'ã', '漢\u0301'].flatMap((x) => [...x]));
	expect(typeKeys('a€ñçã', 'es').missing).toEqual(['ã']);
	expect(typeKeys('a€ñçã', 'latam').missing).toEqual(['€', 'ç', 'ã']);
});

test('AltGr se suelta con su tecla, y el teclado elegido se recuerda', () => {
	const log: string[] = [];
	stroke((_, code, down) => log.push((down ? '+' : '-') + code), typeKeys('@', 'latam').keys[0]);
	expect(log).toEqual(['+AltRight', '+KeyQ', '-KeyQ', '-AltRight']);
	const kept = new Map<string, string>();
	vi.stubGlobal('localStorage', { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => kept.set(k, v) });
	expect(loadLayout()).toBe('us');
	saveLayout('latam');
	expect(loadLayout()).toBe('latam');
	kept.set('nidal.keyboard', 'otro');
	expect(loadLayout()).toBe('us');
	vi.unstubAllGlobals();
});

test('suelta al revés de como pulsa', () => {
	const log: string[] = [];
	const send = (_: number, code: string, down: boolean) => log.push((down ? '+' : '-') + code);
	press(send, COMBOS['Ctrl+Alt+F2']);
	expect(log).toEqual(['+ControlLeft', '+AltLeft', '+F2', '-F2', '-AltLeft', '-ControlLeft']);
	log.length = 0;
	stroke(send, typeKeys('A').keys[0]);
	expect(log).toEqual(['+ShiftLeft', '+KeyA', '-KeyA', '-ShiftLeft']);
});

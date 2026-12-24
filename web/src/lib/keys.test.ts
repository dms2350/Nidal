import { expect, test } from 'vitest';
import { COMBOS, press, stroke, typeKeys } from './keys.ts';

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
	const { keys, missing } = typeKeys(ascii);
	expect(missing).toEqual([]);
	expect(keys.every((k) => k.code)).toBe(true);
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

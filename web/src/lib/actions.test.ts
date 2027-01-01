import { expect, test } from 'vitest';
import { split, type Action } from './actions.ts';

const a = (label: string, danger = false): Action => ({ icon: 'info', label, danger });
const names = (r: ReturnType<typeof split>) => [r.shown.map((x) => x.label).join(''), r.menu.map((x) => x.label).join('')];

test('hasta tres, a la vista; lo que borra, al final', () => {
	expect(names(split([a('x', true), a('b'), false, a('c'), undefined], false))).toEqual(['bcx', '']);
});

test('con más de tres, el resto al menú, y lo que borra siempre en él', () => {
	expect(names(split([a('a'), a('b'), a('c'), a('d'), a('x', true)], false))).toEqual(['abc', 'dx']);
	expect(names(split([a('a'), a('b'), a('x', true), a('y', true)], false))).toEqual(['ab', 'xy']);
});

test('en pantallas estrechas, todas al menú', () => {
	expect(names(split([a('x', true), a('b')], true))).toEqual(['', 'bx']);
	expect(names(split([null], true))).toEqual(['', '']);
});

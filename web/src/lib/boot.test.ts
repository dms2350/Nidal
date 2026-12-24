import { expect, test } from 'vitest';
import { bootOrder } from './boot.ts';

const vm = { boot_order: [] as string[], data_disks: [{ slot: 2 }], extra_nics: [{ slot: 1 }], cdroms: [null, null] } as unknown as Parameters<typeof bootOrder>[0];

test('sin elegir, el disco del sistema y el CD 0; detrás, los demás', () => {
	expect(bootOrder(vm)).toEqual(['disk0', 'cd0', 'disk2', 'cd1', 'net0', 'net1']);
});

test('lo que ya no está se quita y lo nuevo va al final', () => {
	expect(bootOrder({ ...vm, boot_order: ['net0', 'disk3', 'disk0'] })).toEqual(['net0', 'disk0', 'disk2', 'cd0', 'cd1', 'net1']);
});

import { describe, expect, it } from 'vitest';
import { freeName, full, newHosts, urlAt, without, words } from './hostnet.ts';

const nic = full({ name: 'eno1', kind: 'nic' });
const br0 = full({ name: 'br0', kind: 'bridge', ports: ['eno1'], addresses: ['192.168.1.10/24'] });
const live = [{ name: 'br0', addresses: ['192.168.1.10/24', 'fd00::10/64'] }];

describe('red del equipo', () => {
	it('avisa solo si se pierde la dirección por la que se entra', () => {
		const moved = { ...br0, addresses: ['192.168.1.20/24'] };
		expect(newHosts('192.168.1.10', [nic, br0], [nic, moved], live)).toEqual(['192.168.1.20']);
		expect(newHosts('192.168.1.10', [nic, br0], [nic, { ...br0, mtu: 9000 }], live)).toBeNull();
		expect(newHosts('192.168.1.10', [nic, br0], [nic, { ...br0, addresses: [], dhcp: true }], live)).toEqual([]);
		expect(newHosts('nidal.casa', [nic, br0], [nic, moved], live)).toBeNull();
		expect(newHosts('10.0.0.1', [nic, br0], [nic, moved], live)).toBeNull();
		// La misma interfaz sigue pidiendo su dirección al router.
		const auto = full({ name: 'br0', kind: 'bridge', ports: ['eno1'], dhcp: true });
		expect(newHosts('192.168.1.10', [nic, auto], [nic, { ...auto, comment: 'x' }], live)).toBeNull();
		expect(newHosts('[fd00::10]', [nic, br0], [nic, moved], live)).toEqual(['192.168.1.20']);
	});

	it('quitar una interfaz quita lo que iba sobre ella', () => {
		const vlan = full({ name: 'vlan5', kind: 'vlan', parent: 'br0', vlan: 5 });
		const br1 = full({ name: 'br1', kind: 'bridge', ports: ['vlan5'] });
		expect(without([nic, br0, vlan, br1], 'br0')).toEqual([nic, { ...br1, ports: [] }]);
	});

	it('nombres, listas y direcciones', () => {
		expect(freeName('bridge', [br0])).toBe('br1');
		expect(words(' 1.1.1.1, 9.9.9.9\n')).toEqual(['1.1.1.1', '9.9.9.9']);
		expect(urlAt('192.168.1.20', '8443', '/confirm#a')).toBe('https://192.168.1.20:8443/confirm#a');
		expect(urlAt('fd00::1', '', '/')).toBe('https://[fd00::1]/');
	});
});

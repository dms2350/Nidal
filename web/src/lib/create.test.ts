import { describe, expect, it } from 'vitest';
import { buildRequest, excess, guessOs, osDefaults, sizesFor, suggestExtraIso, suggestSize, validateForm, type CreateForm } from './create';

const base: CreateForm = {
	source: 'cloud',
	image: 'debian-13',
	name: ' web ',
	number: null,
	user: '',
	vcpus: 2,
	memoryGb: 1,
	diskGb: null,
	firmware: 'bios',
	sshKeys: '  ssh-ed25519 AAAA a@b  \n\n ssh-rsa BBBB c@d\n',
	extraIso: 'virtio-win.iso',
	network: '',
	ip: '',
	gateway: '',
	diskBus: 'virtio',
	nicModel: 'virtio',
	node: '',
	store: '',
	cpu: 'host',
	tpm: false,
	secureBoot: false,
	guestAgent: true,
	os: 'linux',
	tags: 'Prod, db',
	autostart: true,
	startOrder: 0,
	stopTimeout: 30,
	ha: false,
	start: true,
	dataDisks: [],
	extraNics: []
};

describe('sistema operativo', () => {
	const isos = [{ name: 'virtio-win-0.1.iso', format: 'iso' }] as Parameters<typeof osDefaults>[1];

	it('Windows 11 lleva UEFI, Secure Boot, TPM y el CD de drivers', () => {
		expect(osDefaults('windows11', isos)).toMatchObject({ firmware: 'uefi', secureBoot: true, tpm: true, diskBus: 'sata', nicModel: 'e1000', extraIso: 'virtio-win-0.1.iso' });
		expect(osDefaults('windows', [])).toMatchObject({ firmware: 'bios', tpm: false, extraIso: '' });
		expect(osDefaults('linux', isos)).toMatchObject({ firmware: 'bios', diskBus: 'virtio', extraIso: '' });
	});

	it('se adivina por el nombre de la ISO', () => {
		expect(guessOs('Win11_24H2_Spanish_x64.iso')).toBe('windows11');
		expect(guessOs('windows-server-2022.iso')).toBe('windows');
		expect(guessOs('virtio-win-0.1.iso')).toBe('linux');
		expect(guessOs('debian-13.iso')).toBe('linux');
		expect(guessOs('OPNsense-25.iso')).toBe('other');
	});
});

describe('recursos según lo que hay', () => {
	const GB = 1024 ** 3;
	const names = (r: Parameters<typeof sizesFor>[1], os: Parameters<typeof sizesFor>[0] = 'linux') => sizesFor(os, r).map(([s]) => s);

	it('solo se ofrecen los tamaños que caben', () => {
		expect(names({})).toEqual(['small', 'medium', 'large']);
		expect(names({ cpus: 8, memoryMb: 4096, disk: 100 * GB })).toEqual(['small', 'medium']);
		expect(names({ cpus: 1, memoryMb: 65536, disk: 100 * GB })).toEqual(['small']);
		expect(names({ cpus: 8, memoryMb: 65536, disk: 15 * GB })).toEqual(['small']);
		expect(names({ cpus: 8, memoryMb: 4095 }, 'windows11')).toEqual([]);
		// El disco, nunca menor que la imagen.
		expect(sizesFor('linux', {}, 30)[0]).toEqual(['small', [1, 1, 30]]);
	});

	it('se propone el mediano si sobra RAM', () => {
		expect(suggestSize('linux', { cpus: 8, memoryMb: 16384 })).toEqual([2, 4, 20]);
		expect(suggestSize('linux', { cpus: 8, memoryMb: 16383 })).toEqual([1, 1, 10]);
		expect(suggestSize('linux', { cpus: 8, memoryMb: 512 })).toBeUndefined();
	});

	it('avisa de lo que se pasa, y solo si se sabe', () => {
		const f = { ...base, vcpus: 9, memoryGb: 4.5, diskGb: 10, dataDisks: [20] };
		expect(excess(f, {})).toEqual([]);
		expect(excess(f, { cpus: 8, memoryMb: 4096, disk: 29 * GB })).toEqual(['vcpus', 'memory', 'disk']);
		expect(excess(f, { cpus: 9, memoryMb: 4608, disk: 30 * GB })).toEqual([]);
		expect(validateForm({ ...f, memoryGb: 0.5 }).some((p) => p.field === 'memory_mb')).toBe(false);
		expect(validateForm({ ...f, memoryGb: 257 }).some((p) => p.field === 'memory_mb')).toBe(true);
	});
});

describe('alta con discos, tarjetas y ajustes', () => {
	it('los manda; HA solo con un almacén compartido', () => {
		const f = { ...base, ha: true, dataDisks: [5], extraNics: [{ network: 'lan', model: 'e1000' as const }], start: false, startOrder: 2 };
		expect(buildRequest(f)).toMatchObject({ tags: ['prod', 'db'], ha: false, data_disks: [{ size_gb: 5 }], extra_nics: [{ network: 'lan', model: 'e1000' }], start: false, start_order: 2 });
		expect(buildRequest({ ...f, store: 'vg/pool' }).ha).toBe(false);
		expect(buildRequest({ ...f, store: 'nas' }).ha).toBe(true);
	});

	it('avisa de lo que el servidor rechazaría', () => {
		const bad = validateForm({ ...base, dataDisks: [null], tags: 'a_b', startOrder: -1 }).map((e) => e.field);
		expect(bad).toEqual(expect.arrayContaining(['data_disks', 'tags', 'start_order']));
	});
});

describe('buildRequest', () => {
	it('cloud: recorta y quita las claves vacías y no manda extra_iso', () => {
		const r = buildRequest(base);
		expect(r.ssh_keys).toEqual(['ssh-ed25519 AAAA a@b', 'ssh-rsa BBBB c@d']);
		expect(r).not.toHaveProperty('extra_iso');
		expect(r.guest_agent).toBe(true);
		expect(buildRequest({ ...base, guestAgent: false }).guest_agent).toBe(false);
		expect(r).toMatchObject({ name: 'web', image: 'debian-13', vcpus: 2, memory_mb: 1024, disk_gb: null, network: null });
		expect(buildRequest({ ...base, network: 'lan' }).network).toBe('lan');
		expect(r.node).toBeNull();
		expect(buildRequest({ ...base, node: 'n2' }).node).toBe('n2');
		expect(buildRequest(base).store).toBeNull();
		expect(buildRequest({ ...base, store: 'nas' }).store).toBe('nas');
		expect(buildRequest({ ...base, cpu: 'EPYC' }).cpu).toBe('EPYC');
		expect(buildRequest({ ...base, tpm: true }).tpm).toBe(true);
		expect(buildRequest({ ...base, os: 'windows' }).rtc_local).toBe(true);
		expect(buildRequest(base).rtc_local).toBe(false);
		expect(buildRequest({ ...base, secureBoot: true }).secure_boot).toBe(false);
		expect(buildRequest({ ...base, secureBoot: true, firmware: 'uefi' }).secure_boot).toBe(true);
		expect(buildRequest({ ...base, network: 'lan', ip: ' 192.168.1.50/24 ', gateway: '192.168.1.1' })).toMatchObject({
			ip: '192.168.1.50/24',
			gateway: '192.168.1.1'
		});
		expect(r).toMatchObject({ ip: null, gateway: null });
	});
	it('ISO: no manda claves, sugiere 20 GB y lleva el segundo CD', () => {
		const r = buildRequest({ ...base, source: 'iso', image: 'alpine.iso' });
		expect(r).not.toHaveProperty('ssh_keys');
		expect(r.disk_gb).toBe(20);
		expect(r.extra_iso).toBe('virtio-win.iso');
		expect(buildRequest({ ...base, source: 'iso', diskGb: 40, extraIso: '', name: '' })).toMatchObject({
			disk_gb: 40,
			extra_iso: null,
			name: null
		});
	});
});

describe('validateForm', () => {
	const fields = (f: CreateForm) => validateForm(f).map((e) => e.field);
	it('acepta un formulario correcto', () => {
		expect(fields(base)).toEqual([]);
	});
	it('Windows tiene más margen para apagarse, y se puede cambiar', () => {
		expect(osDefaults('windows11', []).stopTimeout).toBe(180);
		expect(osDefaults('windows', []).stopTimeout).toBe(180);
		expect(osDefaults('linux', []).stopTimeout).toBe(30);
		expect(buildRequest({ ...base, stopTimeout: 120 }).shutdown_timeout).toBe(120);
		for (const stopTimeout of [9, 301, 30.5, null as never]) expect(fields({ ...base, stopTimeout })).toEqual(['shutdown_timeout']);
	});
	it('IP fija: con prefijo y siempre con puerta de enlace', () => {
		expect(fields({ ...base, ip: '192.168.1.50/24', gateway: '192.168.1.1' })).toEqual([]);
		expect(fields({ ...base, ip: '192.168.1.50', gateway: '192.168.1.1' })).toEqual(['ip']);
		expect(fields({ ...base, ip: '192.168.1.300/24', gateway: '192.168.1.1' })).toEqual(['ip']);
		expect(fields({ ...base, ip: '192.168.1.50/24' })).toEqual(['gateway']);
		expect(fields({ ...base, gateway: '192.168.1.1' })).toEqual(['ip']);
	});
	it('el número y el usuario van solo si se piden', () => {
		expect(buildRequest(base)).toMatchObject({ number: null, user: null });
		expect(buildRequest({ ...base, number: 250, user: ' ana ' })).toMatchObject({ number: 250, user: 'ana' });
		for (const number of [99, 100.5, 1_000_000_000]) expect(fields({ ...base, number })).toEqual(['number']);
	});
	it('rechaza lo que rechazaría el servidor', () => {
		expect(fields({ ...base, name: 'Web_1' })).toEqual(['name']);
		expect(fields({ ...base, vcpus: 0 })).toEqual(['vcpus']);
		expect(fields({ ...base, vcpus: 65 })).toEqual(['vcpus']);
		expect(fields({ ...base, memoryGb: 0.125 })).toEqual(['memory_mb']);
		expect(fields({ ...base, diskGb: 5000 })).toEqual(['disk_gb']);
		expect(fields({ ...base, image: '' })).toEqual(['image']);
	});
	it('claves opcionales (disco importado) pero válidas; sin claves no hay IP fija', () => {
		expect(fields({ ...base, sshKeys: '\n ' })).toEqual([]);
		expect(fields({ ...base, sshKeys: '', ip: '192.168.1.50/24', gateway: '192.168.1.1' })).toEqual(['ip']);
		expect(fields({ ...base, sshKeys: 'password123' })).toEqual(['ssh_keys']);
		expect(fields({ ...base, source: 'iso', sshKeys: '' })).toEqual([]);
	});
});

describe('suggestExtraIso', () => {
	it('elige la primera ISO de virtio-win', () => {
		const imgs = [
			{ name: 'alpine.iso', format: 'iso' },
			{ name: 'virtio-win-0.1.iso', format: 'iso' },
			{ name: 'virtio-win-qcow', format: 'qcow2' }
		];
		expect(suggestExtraIso(imgs)).toBe('virtio-win-0.1.iso');
		expect(suggestExtraIso(imgs.slice(0, 1))).toBe('');
	});
});

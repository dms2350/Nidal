import { describe, expect, it } from 'vitest';
import { setLang } from './i18n/index.svelte.ts';
import { actionLabel, clampPct, formatBytes, formatPct, formatQemu, formatIp, formatMs, formatRam, formatRate, formatUptime, lastDay, lastDayEnd, parseTags, taskTarget, toGb, toMb } from './format';

setLang('es');

describe('format', () => {
	it('bytes en unidades binarias', () => {
		expect(formatBytes(0)).toBe('0 B');
		expect(formatBytes(1023)).toBe('1023 B');
		expect(formatBytes(1536)).toBe('1,5 KB');
		expect(formatBytes(512 * 1024 * 1024)).toBe('512 MB');
		expect(formatBytes(10 * 1024 ** 3)).toBe('10 GB');
		expect(formatBytes(3 * 1024 ** 5)).toBe('3072 TB');
		expect(formatBytes(-1)).toBe('–');
		expect(formatBytes(NaN)).toBe('–');
	});

	it('RAM en GB, y de vuelta a la misma', () => {
		expect([512, 1024, 1536, 700, 256].map(formatRam)).toEqual(['0,5 GB', '1 GB', '1,5 GB', '0,68 GB', '0,25 GB']);
		for (const mb of [256, 700, 1000, 1023, 4097, 262144]) expect(toMb(toGb(mb))).toBe(mb);
		expect(toMb(0.5)).toBe(512);
	});
	it('caducidad: el día elegido entra entero', () => {
		const end = lastDayEnd('2027-03-31')!;
		expect(new Date(end * 1000)).toEqual(new Date(2027, 3, 1));
		expect(lastDay(end)).toBe('2027-03-31');
		expect(lastDay(end + 60)).toBe('2027-04-01');
		expect([lastDay(null), lastDayEnd('')]).toEqual(['', null]);
	});
	it('tasas y porcentajes', () => {
		expect(formatRate(2048)).toBe('2,0 KB/s');
		expect(formatRate(115.90597707139968)).toBe('116 B/s');
		expect(formatPct(5.25)).toBe('5,3 %');
		expect(formatPct(73.4)).toBe('73 %');
		expect(formatPct(NaN)).toBe('–');
	});
});

describe('formatQemu y clampPct', () => {
	it('deja solo la versión de QEMU', () => {
		expect(formatQemu('QEMU emulator version 10.0.13 (Debian 1:10.0.13+ds-0+deb13u1)')).toBe('QEMU 10.0.13');
		expect(formatQemu('QEMU 8.2')).toBe('QEMU 8.2');
		expect(formatQemu('desconocido')).toBe('desconocido');
	});
	it('acota porcentajes', () => {
		expect([clampPct(-3), clampPct(50), clampPct(140), clampPct(NaN)]).toEqual([0, 50, 100, 0]);
	});
});

describe('formatIp', () => {
	it('dice de dónde sale la IP', () => {
		expect(formatIp({ ip: '10.77.0.2', ip_source: 'assigned' })).toBe('10.77.0.2');
		expect(formatIp({ ip: '192.168.1.50', ip_source: 'static' })).toBe('192.168.1.50 (fija)');
		expect(formatIp({ ip: '192.168.1.77', ip_source: 'observed' })).toBe('192.168.1.77 (DHCP del router)');
		expect(formatIp({ ip: null, ip_source: null })).toBe('esperando tráfico de la VM');
	});

	it('tiempo encendida', () => {
		expect(formatUptime(59)).toBe('0 min');
		expect(formatUptime(3 * 3600 + 5 * 60)).toBe('3 h 5 min');
		expect(formatUptime(2 * 86400 + 3600 + 60)).toBe('2 d 1 h');
		expect(formatUptime(-5)).toBe('0 min');
	});

	it('duración', () => {
		expect([null, 0, 850, 12_400, 75_000, 3_700_000].map(formatMs)).toEqual(['–', '0 s', '0,9 s', '12 s', '1 min 15 s', '1 h 1 min']);
	});

	it('etiquetas y acciones', () => {
		expect(parseTags(' Prod, db  web,prod ')).toEqual(['prod', 'db', 'web']);
		expect(parseTags('')).toEqual([]);
		expect(actionLabel('force_stop')).toBe('Forzar apagado');
		expect(actionLabel('otra')).toBe('otra');
	});
});

describe('formato en inglés', () => {
	it('punto decimal y etiquetas traducidas', () => {
		setLang('en');
		expect(formatBytes(1536)).toBe('1.5 KB');
		expect(actionLabel('force_stop')).toBe('Force stop');
		expect(formatIp({ ip: '192.168.1.50', ip_source: 'static' })).toBe('192.168.1.50 (static)');
		setLang('es');
	});
});

it('el destino de una tarea no enseña códigos de cosas borradas', () => {
	const id = '22350a22-a9c8-4a29-ba9a-ec3760ce66eb';
	expect(taskTarget({ target_id: id, target_name: 'web-01' })).toBe('web-01');
	expect(taskTarget({ target_id: id, target_name: 'web-01', target_number: 100 })).toBe('100 (web-01)');
	expect(taskTarget({ target_id: 'debian-13', target_name: null })).toBe('debian-13');
	expect(taskTarget({ target_id: id, target_name: null })).toBe('–');
});

import { expect, test } from 'vitest';
import { SERVICES, serviceRules } from './firewall.ts';

test('un servicio añade una regla por puerto, y todos son válidos', () => {
	expect(serviceRules('DNS').map((r) => [r.proto, r.port])).toEqual([['udp', '53'], ['tcp', '53']]);
	expect(serviceRules('nada')).toEqual([]);
	for (const [name, ports] of SERVICES)
		for (const [proto, port] of ports) expect(proto === 'icmp' ? port === '' : /^\d+(-\d+)?$/.test(port), name).toBe(true);
});

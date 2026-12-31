import { describe, expect, it } from 'vitest';
import { buildConfig, buildContainer, configForm, containerExcess, newContainer, validateContainer } from './container.ts';

const ready = () => ({ ...newContainer(), template: 'debian-13.ct', password: 'secreta', password2: 'secreta' });
const fields = (f: ReturnType<typeof ready>) => validateContainer(f).map((e) => e.field);

describe('container form', () => {
	it('sends MiB and leaves out what was not chosen', () => {
		const r = buildContainer({ ...ready(), memoryGb: 0.5, tags: 'web, prod' });
		expect(r).toMatchObject({ memory_mb: 512, name: null, ip: null, tags: ['web', 'prod'], ssh_keys: [] });
		expect(r.config).toEqual({ swap_mb: 512, nesting: true, ip6: null, gateway6: null, dns: [], search: null });
	});
	it('keeps what it does not show when saving another thing', () => {
		for (const c of [
			{ swap_mb: 100, nesting: false, ip6: 'none', gateway6: null, dns: ['1.1.1.1', '9.9.9.9'], search: 'casa.lan' },
			{ swap_mb: 0, nesting: true, ip6: 'fd00::5/64', gateway6: 'fd00::1', dns: [], search: null }
		])
			expect(buildConfig(configForm(c))).toEqual(c);
	});
	it('needs a way in, typed twice', () => {
		expect(fields(ready())).toEqual([]);
		expect(fields({ ...ready(), password2: 'otra' })).toEqual(['password2']);
		expect(fields({ ...ready(), password: '', password2: '' })).toEqual(['password']);
		expect(fields({ ...ready(), password: '', password2: '', sshKeys: 'ssh-ed25519 AAAA a' })).toEqual([]);
		expect(fields({ ...ready(), memoryGb: 0.03 })).toEqual(['memory_mb']);
	});
	it('warns about what does not fit', () => {
		expect(containerExcess(ready(), {})).toEqual([]);
		expect(containerExcess(ready(), { cpus: 4, memoryMb: 256, disk: 1024 ** 3 })).toEqual(['memory', 'disk']);
	});
});

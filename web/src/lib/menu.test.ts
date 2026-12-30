import { describe, expect, it } from 'vitest';
import { context, DC_MENU, isCurrent, nodeMenu, visible, vmTabs } from './menu.ts';

const u = (s: string) => new URL(s, 'https://n');

describe('menú', () => {
	it('elige el contexto por la ruta', () => {
		expect(context(u('/vms/abc?tab=hardware'))).toEqual({ kind: 'vm', id: 'abc' });
		expect(context(u('/vms/new'))).toEqual({ kind: 'dc' });
		expect(context(u('/nodes/n1'))).toEqual({ kind: 'node', id: 'n1' });
		expect(context(u('/images?node=n1'))).toEqual({ kind: 'node', id: 'n1' });
		expect(context(u('/tasks'))).toEqual({ kind: 'dc' });
	});

	it('quita lo que no se puede ver y los grupos vacíos', () => {
		const labels = visible(DC_MENU, () => false).map((i) => i.label);
		expect(labels).not.toContain('nav.ha');
		expect(labels).toContain('nav.storage');
		// Cada uno gestiona sus propios tokens.
		expect(visible(DC_MENU, () => false).find((i) => i.label === 'nav.permissions')?.children?.map((i) => i.href)).toEqual(['/tokens']);
		expect(visible(DC_MENU, () => false).find((i) => i.label === 'nav.storage')?.children?.map((i) => i.href)).toEqual(['/backups']);
		expect(visible(nodeMenu('n1'), () => true)).toHaveLength(12);
	});

	it('marca el enlace activo', () => {
		expect(isCurrent('/', u('/'))).toBe(true);
		expect(isCurrent('/', u('/vms'))).toBe(false);
		expect(isCurrent('/tasks', u('/tasks/t1'))).toBe(true);
		expect(isCurrent('/vms/a?tab=resumen', u('/vms/a'))).toBe(true);
		expect(isCurrent('/vms/a?tab=consola', u('/vms/a?tab=resumen'))).toBe(false);
		expect(isCurrent('/vms?node=n1', u('/vms?node=n1'))).toBe(true);
	});

	it('Migrar solo con permiso', () => {
		expect(vmTabs(false, true).map(([id]) => id)).not.toContain('migrar');
		expect(vmTabs(true, false).map(([id]) => id)).toContain('migrar');
		expect(vmTabs(true, false).map(([id]) => id)).not.toContain('permisos');
		expect(vmTabs(false, true).map(([id]) => id)).toContain('permisos');
	});
});

import { render } from 'svelte/server';
import { afterEach, expect, test } from 'vitest';
import FirewallEditor from './components/FirewallEditor.svelte';
import NotesEditor from './components/NotesEditor.svelte';
import { session } from './session.svelte.ts';

// Al renderizar en el servidor no corre onMount: es la página antes de cargar, o si la carga falla.
afterEach(() => {
	session.me = null;
});

test('el cortafuegos no se puede guardar sin haber cargado las reglas', () => {
	expect(render(FirewallEditor, { props: { url: '/api/firewall' } }).body).not.toContain('<form');
});

test('las notas no se pueden escribir ni guardar sin haberlas cargado', () => {
	session.me = { id: '1', username: 'a', privileges: ['Sys.Modify'], vm_privileges: {} } as unknown as typeof session.me;
	const { body } = render(NotesEditor, { props: { node: null } });
	expect(body).toMatch(/<textarea[^>]* readonly/);
	expect(body).toMatch(/<button[^>]* disabled/);
});

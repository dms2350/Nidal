import type { Icon } from './menu.ts';

/** Una acción de una fila, una tarjeta o la cabecera de una ficha. La pinta `Actions.svelte`. */
export type Action = {
	icon: Icon;
	/** Lo que hace, en una o dos palabras: el letrero del icono y el texto en el menú. */
	label: string;
	/** Nombre completo para lectores de pantalla, cuando en la página hay varias iguales. */
	name?: string;
	/** Qué más conviene saber, o por qué ahora no se puede. */
	hint?: string;
	disabled?: boolean;
	/** Borra algo: en rojo y la última. */
	danger?: boolean;
	/** Enseña u oculta algo: si está a la vista. */
	expanded?: boolean;
	href?: string;
	run?: () => unknown;
};
export type MaybeAction = Action | false | null | undefined;

const MAX = 3;

/** Hasta tres, todas a la vista; con más, las tres primeras y el resto en el menú, donde va siempre lo que borra. En pantallas
 * estrechas no hay ratón que enseñe el letrero: todas al menú, con su nombre. */
export function split(items: MaybeAction[], narrow: boolean): { shown: Action[]; menu: Action[] } {
	const all = items.filter((a) => !!a);
	const safe = all.filter((a) => !a.danger);
	const list = [...safe, ...all.filter((a) => a.danger)];
	if (narrow) return { shown: [], menu: list };
	if (list.length <= MAX) return { shown: list, menu: [] };
	const n = Math.min(MAX, safe.length);
	return { shown: list.slice(0, n), menu: list.slice(n) };
}

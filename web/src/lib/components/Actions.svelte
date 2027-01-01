<script lang="ts" module>
	import { MediaQuery } from 'svelte/reactivity';

	const narrow = new MediaQuery('max-width: 639px');
</script>

<script lang="ts">
	import { split, type Action, type MaybeAction } from '#lib/actions.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { hideTip, tip } from '#lib/tip.ts';
	import Icon from './Icon.svelte';

	let {
		items,
		of,
		button
	}: {
		/** En orden: las tres primeras son las que quedan a la vista. */
		items: MaybeAction[];
		/** De qué son, para el nombre del menú. */
		of?: string;
		/** Con texto («Añadir»), un solo botón que las abre todas. */
		button?: string;
	} = $props();

	const id = $props.id();
	let parts = $derived(split(items, narrow.current || !!button));
	let menu = $state<HTMLElement>();
	let opener = $state<HTMLElement>();
	// Cerrado no se pinta: en una tabla larga serían miles de botones que no se ven.
	let open = $state(false);

	const close = () => menu?.matches(':popover-open') && menu.hidePopover();
	const entries = () => [...(menu?.querySelectorAll<HTMLElement>('[role=menuitem]') ?? [])];

	function place() {
		if (!menu || !opener || !open) return;
		const r = opener.getBoundingClientRect();
		const { offsetWidth: w, offsetHeight: h } = menu;
		menu.style.left = `${Math.max(4, r.right - w)}px`;
		menu.style.top = `${r.bottom + h + 8 > window.innerHeight ? Math.max(4, r.top - h - 4) : r.bottom + 4}px`;
		entries()[0]?.focus({ preventScroll: true });
		// Al desplazar la página se quedaría suelto.
		document.addEventListener('scroll', (e) => e.target !== menu && close(), { once: true, capture: true });
	}

	/** Se vacía ya cerrado (`toggle`): antes, el foco no sabría volver al botón. */
	function toggling(e: ToggleEvent) {
		if (e.newState !== 'open') return;
		open = true;
		// En el siguiente cuadro ya tiene contenido y medidas.
		requestAnimationFrame(place);
	}

	function keydown(e: KeyboardEvent) {
		if (e.key === 'Tab') return void close();
		const all = entries();
		const i = all.indexOf(document.activeElement as HTMLElement);
		const to = { ArrowDown: i + 1, ArrowUp: i - 1 + all.length, Home: 0, End: all.length - 1 }[e.key];
		if (to === undefined) return;
		e.preventDefault();
		all[to % all.length]?.focus();
	}

	function press(e: MouseEvent, a: Action) {
		if (a.disabled) return e.preventDefault();
		hideTip();
		close();
		a.run?.();
	}
</script>

{#snippet control(a: Action, inside: boolean)}
	<!-- `aria-disabled` y no `disabled`: así se puede enfocar y leer por qué no se puede. -->
	<svelte:element
		this={a.href ? 'a' : 'button'}
		type={a.href ? undefined : 'button'}
		href={a.disabled ? undefined : a.href}
		role={inside ? 'menuitem' : undefined}
		tabindex={inside ? -1 : undefined}
		class={[inside ? 'menu-item' : 'icon-btn', a.danger && 'danger']}
		aria-label={a.name ?? (inside ? undefined : a.label)}
		{...{ 'aria-description': a.hint }}
		aria-disabled={a.disabled || undefined}
		aria-expanded={a.expanded}
		onclick={(e: MouseEvent) => press(e, a)}
		{@attach tip(inside ? a.hint : a.hint ? `${a.label}: ${a.hint}` : a.label)}
	>
		<Icon name={a.icon} />{#if inside}<span>{a.label}</span>{/if}
	</svelte:element>
{/snippet}

<div class="actions flex items-center gap-0.5">
	{#each parts.shown as a (a.label)}{@render control(a, false)}{/each}
	{#if parts.menu.length}
		{@const label = of ? t('actions.moreOf', { name: of }) : t('actions.more')}
		<button
			bind:this={opener}
			type="button"
			class={button ? 'btn btn-sm inline-flex items-center gap-1' : 'icon-btn'}
			popovertarget={id}
			aria-haspopup="menu"
			aria-expanded={open}
			aria-label={button ? undefined : label}
			onclick={hideTip}
			{@attach tip(button ? undefined : t('actions.more'))}>{#if button}<Icon name="plus" size={14} />{button}{:else}<Icon name="more" />{/if}</button
		>
		<div bind:this={menu} {id} popover="auto" role="menu" tabindex="-1" aria-label={button ?? label} class="menu" onbeforetoggle={toggling} ontoggle={(e) => (open = e.newState === 'open')} onkeydown={keydown}>
			{#if open}
				{#each parts.menu as a, i (a.label)}
					{#if a.danger && i && !parts.menu[i - 1].danger}<div class="menu-line" role="separator"></div>{/if}
					{@render control(a, true)}
				{/each}
			{/if}
		</div>
	{/if}
</div>

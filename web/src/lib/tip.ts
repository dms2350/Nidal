// Letrero con el nombre de un control. El `title` del navegador no sale al llegar con el teclado, y dentro de una tabla un letrero
// normal quedaría recortado: este es uno solo para toda la página, en la capa de arriba.
let box: HTMLElement | undefined;
let owner: HTMLElement | undefined;

export function hideTip() {
	owner = undefined;
	if (box?.matches(':popover-open')) box.hidePopover();
}

function show(el: HTMLElement, text: string) {
	if (!box?.isConnected) {
		box = document.createElement('div');
		box.className = 'tip';
		box.popover = 'manual';
		// Quien no ve la pantalla ya lo tiene en el `aria-label` del control.
		box.ariaHidden = 'true';
		document.body.append(box);
		document.addEventListener('keydown', (e) => e.key === 'Escape' && hideTip());
		document.addEventListener('scroll', hideTip, true);
	}
	owner = el;
	box.textContent = text;
	if (!box.matches(':popover-open')) box.showPopover();
	const r = el.getBoundingClientRect();
	const { offsetWidth: w, offsetHeight: h } = box;
	box.style.left = `${Math.max(4, Math.min(r.left + r.width / 2 - w / 2, document.documentElement.clientWidth - w - 4))}px`;
	box.style.top = `${r.bottom + h + 8 > window.innerHeight ? r.top - h - 6 : r.bottom + 6}px`;
}

/** `{@attach tip('Borrar')}`: sale al pasar el ratón y al enfocar con el teclado. */
export const tip = (text: string | undefined) => (el: HTMLElement) => {
	if (!text) return;
	const enter = (e: PointerEvent) => e.pointerType !== 'touch' && show(el, text);
	// Después: al cerrarse un menú, el foco vuelve a mitad del cierre y ahí no se puede abrir nada.
	const focus = () => requestAnimationFrame(() => el.matches(':focus-visible') && show(el, text));
	const leave = () => owner === el && hideTip();
	// El texto ha cambiado con el letrero puesto.
	if (owner === el) show(el, text);
	el.addEventListener('pointerenter', enter);
	el.addEventListener('pointerleave', leave);
	el.addEventListener('focus', focus);
	el.addEventListener('blur', leave);
	return () => {
		el.removeEventListener('pointerenter', enter);
		el.removeEventListener('pointerleave', leave);
		el.removeEventListener('focus', focus);
		el.removeEventListener('blur', leave);
		// Si solo cambia el texto, el elemento sigue ahí y se vuelve a enganchar enseguida.
		queueMicrotask(() => owner === el && !el.isConnected && hideTip());
	};
};

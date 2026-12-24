// noVNC no publica tipos: solo lo que usa VncConsole.svelte.
declare module '@novnc/novnc' {
	export default class RFB extends EventTarget {
		constructor(
			target: HTMLElement,
			url: string,
			options?: { shared?: boolean; wsProtocols?: string[]; credentials?: { password?: string } }
		);
		scaleViewport: boolean;
		resizeSession: boolean;
		viewOnly: boolean;
		focusOnClick: boolean;
		sendCtrlAltDel(): void;
		sendKey(keysym: number, code: string, down?: boolean): void;
		focus(): void;
		disconnect(): void;
	}
}

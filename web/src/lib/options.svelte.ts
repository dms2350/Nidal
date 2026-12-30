import { api, type Options } from '#lib/api/client.ts';

/** Opciones generales; vacías hasta que se cargan. */
export const options = $state<{ value: Partial<Options> }>({ value: {} });

export async function loadOptions() {
	try {
		options.value = await api<Options>('GET', '/api/options');
	} catch {
		// Solo dan color a las etiquetas: sin ellas se ven en gris.
	}
}

/** Negro o blanco, lo que mejor se lea sobre `#rrggbb` (luminancia de WCAG). */
export function textOn(color: string): string {
	const [r, g, b] = [1, 3, 5].map((i) => {
		const c = parseInt(color.slice(i, i + 2), 16) / 255;
		return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
	});
	return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179 ? '#000000' : '#ffffff';
}

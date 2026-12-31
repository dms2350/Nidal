import { ApiError } from '#lib/api/client.ts';
import { t } from '#lib/i18n/index.svelte.ts';

/** Misma regla que `is_iso_name` del servidor. */
export function isIsoName(name: string): boolean {
	return name.length <= 64 && /^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name) && name.endsWith('.iso');
}

/** ¿Es un disco, y no una ISO? */
export const isDiskFile = (file: string) => /\.(vmdk|ova|vhdx|vhd|qcow2|img|raw)$/i.test(file);

/** Nombre para lo que se descarga: el fichero si es una ISO, y sin su extensión si es un disco. `…/a.iso?x=1` → `a.iso`. */
export function nameFromUrl(url: string): string {
	try {
		const last = decodeURIComponent(new URL(url).pathname.split('/').filter(Boolean).pop() ?? '');
		return isDiskFile(last) ? diskNameFromFile(last) : last;
	} catch {
		return '';
	}
}

/** Misma regla que `is_image_name` del servidor, sin `.iso`: nombre de un disco importado. */
export function isDiskImageName(name: string): boolean {
	return name.length <= 64 && /^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name) && !name.endsWith('.iso');
}

/** `Windows Server 2019.ova` → `windows-server-2019`: nombre propuesto para un disco importado. */
export function diskNameFromFile(file: string): string {
	return file
		.replace(/\.(vmdk|ova|vhdx|vhd|qcow2|img|raw)$/i, '')
		.toLowerCase()
		.replace(/[^a-z0-9._-]+/g, '-')
		.replace(/^[^a-z0-9]+/, '')
		.slice(0, 64);
}

/** Sube un fichero con progreso (fetch no lo da) y devuelve la respuesta JSON. `abort()` la cancela. */
export function uploadFile(url: string, file: File, onProgress: (pct: number) => void) {
	const xhr = new XMLHttpRequest();
	const done = new Promise<unknown>((resolve, reject) => {
		xhr.open('PUT', url);
		xhr.withCredentials = true;
		xhr.setRequestHeader('content-type', 'application/octet-stream');
		xhr.upload.onprogress = (e) => e.lengthComputable && onProgress((e.loaded / e.total) * 100);
		xhr.onload = () => {
			if (xhr.status >= 200 && xhr.status < 300) {
				try {
					return resolve(JSON.parse(xhr.responseText));
				} catch {
					return resolve(null);
				}
			}
			let msg = xhr.statusText;
			try {
				msg = JSON.parse(xhr.responseText).error ?? msg;
			} catch {
				// no es JSON
			}
			reject(new ApiError(xhr.status, msg));
		};
		xhr.onerror = () => reject(new Error(t('upload.netError')));
		xhr.onabort = () => reject(new Error(t('upload.cancelled')));
		xhr.send(file);
	});
	return { done, abort: () => xhr.abort() };
}

import { ApiError } from '#lib/api/client.ts';

/** Misma regla que `is_iso_name` del servidor. */
export function isIsoName(name: string): boolean {
	return name.length <= 64 && /^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name) && name.endsWith('.iso');
}

/** Último segmento de la ruta de la URL, sin consulta ni fragmento: `…/a.iso?x=1` → `a.iso`. */
export function isoNameFromUrl(url: string): string {
	try {
		const last = new URL(url).pathname.split('/').filter(Boolean).pop() ?? '';
		return decodeURIComponent(last);
	} catch {
		return '';
	}
}

/** Sube una ISO con progreso (fetch no lo da). `abort()` cancela la subida. */
export function uploadIso(name: string, file: File, onProgress: (pct: number) => void) {
	const xhr = new XMLHttpRequest();
	const done = new Promise<void>((resolve, reject) => {
		xhr.open('PUT', `/api/isos/${encodeURIComponent(name)}`);
		xhr.withCredentials = true;
		xhr.setRequestHeader('content-type', 'application/octet-stream');
		xhr.upload.onprogress = (e) => e.lengthComputable && onProgress((e.loaded / e.total) * 100);
		xhr.onload = () => {
			if (xhr.status >= 200 && xhr.status < 300) return resolve();
			let msg = xhr.statusText;
			try {
				msg = JSON.parse(xhr.responseText).error ?? msg;
			} catch {
				// no es JSON
			}
			reject(new ApiError(xhr.status, msg));
		};
		xhr.onerror = () => reject(new Error('error de red durante la subida'));
		xhr.onabort = () => reject(new Error('subida cancelada'));
		xhr.send(file);
	});
	return { done, abort: () => xhr.abort() };
}

// La subida vive aquí y no en la página: al navegar dentro de la app sigue y su progreso se ve en
// el aviso del layout. Una recarga completa sí la corta (por eso el aviso de `beforeunload`).
import { errorText } from '#lib/api/client.ts';
import { uploadFile } from '#lib/upload.ts';

class UploadStore {
	name = $state<string | null>(null);
	progress = $state(0);
	error = $state<string | null>(null);
	/** Cambia cuando una subida termina bien, para que la página de imágenes recargue la lista. */
	finished = $state(0);
	#abort: (() => void) | null = null;

	get active() {
		return this.name !== null;
	}

	/**
	 * Lanza la subida (`/api/isos/<name>` o, con `url`, otra ruta); resuelve la respuesta si terminó
	 * bien o `null` si no. Solo una a la vez.
	 */
	async start(name: string, file: File, url = `/api/isos/${encodeURIComponent(name)}`): Promise<unknown> {
		if (this.active) return null;
		this.name = name;
		this.progress = 0;
		this.error = null;
		const up = uploadFile(url, file, (p) => (this.progress = p));
		this.#abort = up.abort;
		try {
			const res = await up.done;
			this.finished++;
			return res ?? {};
		} catch (e) {
			this.error = `${name}: ${errorText(e)}`;
			return null;
		} finally {
			this.name = null;
			this.#abort = null;
		}
	}

	abort() {
		this.#abort?.();
	}
}

export const upload = new UploadStore();

if (typeof window !== 'undefined') {
	window.addEventListener('beforeunload', (e) => {
		if (upload.active) e.preventDefault();
	});
}

import type { ObservedState, StoreStatus } from '#lib/api/client.ts';
import { t } from '#lib/i18n/index.svelte.ts';

/** Textos de cada tipo de almacén, y adónde lleva su nombre. */
export const storeKind = { local: 'st.local', nfs: 'st.nfs', s3: 'st.s3', lvm: 'st.lvm', disk: 'st.disk' } as const;
export const storeHolds = { local: 'st.holdsAll', nfs: 'st.holdsNfs', s3: 'st.holdsS3', lvm: 'st.holdsLvm', disk: 'st.holdsS3' } as const;

/** Su ficha. `local` es una carpeta por nodo: sin saber cuál, la lista. */
export function storeHref(name: string, node?: string | null): string {
	if (name === 'local' && !node) return '/stores';
	return `/stores/${encodeURIComponent(name)}${node ? `?node=${encodeURIComponent(node)}` : ''}`;
}

/** Su punto de estado: el motivo de un fallo va aparte. */
export function storeState(s: StoreStatus): { state: ObservedState; text: string } {
	if (!s.enabled) return { state: 'stopped', text: t('st.disabled') };
	return s.problems.length ? { state: 'error', text: t('st.fails') } : { state: 'running', text: t('st.ready') };
}

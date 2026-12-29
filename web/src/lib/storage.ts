/** Textos de cada tipo de almacén, y adónde lleva su nombre. */
export const storeKind = { local: 'st.local', nfs: 'st.nfs', s3: 'st.s3', lvm: 'st.lvm', disk: 'st.disk' } as const;
export const storeHolds = { local: 'st.holdsAll', nfs: 'st.holdsNfs', s3: 'st.holdsS3', lvm: 'st.holdsLvm', disk: 'st.holdsS3' } as const;

/** Su ficha. `local` es una carpeta por nodo: sin saber cuál, la lista. */
export function storeHref(name: string, node?: string | null): string {
	if (name === 'local' && !node) return '/stores';
	return `/stores/${encodeURIComponent(name)}${node ? `?node=${encodeURIComponent(node)}` : ''}`;
}

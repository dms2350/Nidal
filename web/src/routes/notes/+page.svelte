<script lang="ts">
	import { page } from '$app/state';
	import NotesEditor from '#lib/components/NotesEditor.svelte';
</script>

<NotesEditor node={page.url.searchParams.get('node')} />

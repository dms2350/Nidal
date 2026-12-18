import { defineConfig } from 'vitest/config';
import tailwindcss from '@tailwindcss/vite';
import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';

// En desarrollo, `npm run dev` habla con un nidal-server local. La comprobación de Origin del
// servidor exige `https://<Host>`, así que se reescribe la cabecera `origin` de la petición.
const target = 'https://localhost:8443';
export default defineConfig({
	plugins: [
		tailwindcss(),
		sveltekit({
			compilerOptions: {
				// Force runes mode for the project, except for libraries. Can be removed in svelte 6.
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true
			},
			// SPA: `200.html` es la página de reserva que nidal-server sirve para cualquier ruta.
			adapter: adapter({
				pages: 'build',
				assets: 'build',
				fallback: '200.html',
				precompress: false,
				strict: true
			})
		})
	],
	// noVNC usa await de nivel superior (ES2022).
	build: { target: 'es2022' },
	server: {
		proxy: {
			'/api': { target, secure: false, ws: true, changeOrigin: true, configure: (proxy) => {
					proxy.on('proxyReq', (req) => req.setHeader('origin', target));
					proxy.on('proxyReqWs', (req) => req.setHeader('origin', target));
				}
			}
		},
		// En /mnt/c (drvfs) los cambios de fichero no se detectan: VITE_POLL=1 activa el sondeo.
		watch: process.env.VITE_POLL ? { usePolling: true } : undefined
	},
	test: {
		// Pruebas de funciones puras de src/lib (D32: sin tests de navegador).
		expect: { requireAssertions: true },
		environment: 'node',
		include: ['src/**/*.{test,spec}.{js,ts}']
	}
});

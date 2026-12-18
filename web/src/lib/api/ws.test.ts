import { expect, it } from 'vitest';
import { wsUrl } from './ws';

it('usa wss bajo HTTPS y ws en desarrollo, siempre en el mismo host', () => {
	expect(wsUrl('/api/x', { protocol: 'https:', host: 'nidal.lan:8443' })).toBe('wss://nidal.lan:8443/api/x');
	expect(wsUrl('/api/x', { protocol: 'http:', host: 'localhost:5173' })).toBe('ws://localhost:5173/api/x');
});

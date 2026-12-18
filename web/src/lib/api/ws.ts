/** URL absoluta de un WebSocket del mismo origen: `wss://` bajo HTTPS, `ws://` en desarrollo. */
export function wsUrl(path: string, loc: Pick<Location, 'protocol' | 'host'> = location): string {
	return `${loc.protocol === 'https:' ? 'wss:' : 'ws:'}//${loc.host}${path}`;
}

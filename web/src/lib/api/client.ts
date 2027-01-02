// Cliente de la API. Los tipos salen de openapi.json (npm run gen:api); aquí no se duplica ninguno.
import { tr } from '#lib/i18n/messages.ts';
import type { components } from './schema';

type S = components['schemas'];
export type Instance = S['Instance'];
export type CloudInit = S['CloudInit'];
export type ImageView = S['ImageView'];
export type ContainerConfig = S['ContainerConfig'];
export type ContainerTemplate = S['ContainerTemplate'];
export type CreateContainerRequest = S['CreateContainerRequest'];
export type TaskView = S['TaskView'];
export type NodeView = S['NodeView'];
export type NetworkView = S['NetworkView'];
export type VolumeView = S['VolumeView'];
export type AboutView = S['AboutView'];
export type UpgradeStarted = S['UpgradeStarted'];
export type RuntimeInfo = S['RuntimeInfo'];
export type InstanceEvent = S['InstanceEvent'];
export type InstanceSnapshot = S['InstanceSnapshot'];
export type BackupView = S['BackupView'];
export type BackupJob = S['BackupJob'];
export type BackupJobRequest = S['BackupJobRequest'];
export type BackupStore = S['BackupStore'];
export type StoreStatus = S['StoreStatus'];
export type CertificateView = S['CertificateView'];
export type AcmeRequest = S['AcmeRequest'];
export type AcmeView = S['AcmeView'];
export type MetricServer = S['MetricServer'];
export type NotifyTarget = S['NotifyTarget'];
export type HaRule = S['HaRule'];
export type Replica = S['Replica'];
export type StorePoint = S['StorePoint'];
export type NodeThinPool = S['NodeThinPool'];
export type Firewall = S['Firewall'];
export type Quota = S['Quota'];
export type QuotaView = S['QuotaView'];
export type FirewallGroup = S['FirewallGroup'];
export type FirewallList = S['FirewallList'];
export type FirewallRule = S['FirewallRule'];
export type Point = S['Point'];
export type HostPoint = S['HostPoint'];
export type NodePoint = S['NodePoint'];
export type Snapshot = S['Snapshot'];
export type Me = S['Me'];
export type CreateInstanceRequest = S['CreateInstanceRequest'];
export type ObservedState = S['ObservedState'];
export type ConsoleKind = S['ConsoleKind'];
export type NicModel = S['NicModel'];
export type UsbDevice = S['UsbDevice'];
export type PciDevice = S['PciDevice'];
export type SharedFolder = S['SharedFolder'];
export type HostDisk = S['HostDisk'];
export type Service = S['Service'];
export type LogEntry = S['LogEntry'];
export type HostSettings = S['HostSettings'];
export type HostSsh = S['HostSsh'];
export type NewSshKey = S['NewSshKey'];
export type HostUpdates = S['HostUpdates'];
export type HostsFile = S['HostsFile'];
export type HostNetwork = S['HostNetwork'];
export type NetIface = S['NetIface'];
export type NetPreview = S['NetPreview'];
export type HostFirewall = S['HostFirewallView'];
export type Trial = S['Trial'];
export type TrialStatus = S['TrialStatus'];
export type NodeOptions = S['NodeOptionsView'];
export type CloudImage = S['CloudImage'];
export type DiskOptions = S['DiskOptions'];
export type Priv = S['Priv'];
export type UserView = S['UserView'];
export type UserPermissions = S['UserPermissions'];
export type NewTotp = S['NewTotp'];
export type RecoveryCodes = S['RecoveryCodes'];
export type TokenInfo = S['TokenInfo'];
export type TokenCreated = S['TokenCreated'];
export type GrantView = S['GrantView'];
export type RoleView = S['RoleView'];
export type GroupView = S['GroupView'];
export type EventEntry = S['EventEntry'];
export type NodeEntry = S['NodeEntry'];
export type JoinToken = S['JoinToken'];
export type Options = S['Options'];
export type ProxyView = S['ProxyView'];
export type NodeCapacity = S['NodeCapacity'];
export type LoginNotice = S['LoginNotice'];
export type Notes = S['Notes'];

export interface FieldError {
	field: string;
	message: string;
}

/** El mensaje y los de sus campos, en el idioma de quien mira. */
export class ApiError extends Error {
	fields: FieldError[];

	constructor(
		public status: number,
		message: string,
		fields: FieldError[] = []
	) {
		super(tr(message));
		this.fields = fields.map((f) => ({ ...f, message: tr(f.message) }));
		this.name = 'ApiError';
	}

	/** Mensaje del campo `name` de un 400, si lo hay. */
	field(name: string): string | undefined {
		return this.fields.find((f) => f.field === name)?.message;
	}
}

let onUnauthorized: () => void = () => {};

/** Qué hacer con un 401 (el layout registra la redirección a /login). */
export function setUnauthorizedHandler(fn: () => void) {
	onUnauthorized = fn;
}

/** JSON sobre la cookie de sesión. Un error HTTP se lanza como `ApiError`. */
export async function api<T = void>(method: string, path: string, body?: unknown): Promise<T> {
	const res = await fetch(path, {
		method,
		credentials: 'same-origin',
		headers: body === undefined ? undefined : { 'content-type': 'application/json' },
		body: body === undefined ? undefined : JSON.stringify(body)
	});
	// En el login un 401 es "contraseña incorrecta", no una sesión caducada.
	if (res.status === 401 && path !== '/api/auth/login') onUnauthorized();
	if (!res.ok) {
		let data: { error?: string; fields?: FieldError[] } | null = null;
		try {
			data = await res.json();
		} catch {
			// cuerpo vacío o no JSON
		}
		throw new ApiError(res.status, data?.error ?? res.statusText, data?.fields ?? []);
	}
	// Algunas altas (redes, almacenes) contestan 201 sin cuerpo.
	const text = await res.text();
	return (text ? JSON.parse(text) : undefined) as T;
}

/** Mensaje legible de cualquier error capturado. */
export function errorText(e: unknown): string {
	if (e instanceof ApiError) {
		return e.fields.length
			? `${e.message}: ${e.fields.map((f) => `${f.field} (${f.message})`).join(', ')}`
			: e.message;
	}
	return e instanceof Error ? e.message : String(e);
}

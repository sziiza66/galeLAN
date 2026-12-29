// Desktop LAN API. Network credentials and private keys stay in Rust.
import { invoke } from '$lib/invoke';

type Uuid = string;

export interface Binding {
	ip: string;
	adapter: string;
	port: number;
}

export type Adapter = Omit<Binding, 'port'> & { name: string };

export interface Member {
	id: Uuid;
	name: string;
	online: boolean;
	address: string | null;
	repositoryUuid: Uuid | null;
	publishedReleases: number | null;
	profiles: ProfileSummary[];
}

export interface Group {
	id: Uuid;
	name: string;
	owner: Uuid;
	active: boolean;
	version: number;
	visible: boolean;
	checkUpdates: boolean;
	binding: Binding;
	members: Member[];
}

export interface Offer {
	id: Uuid;
	group: Uuid;
	groupName: string;
	name: string | null;
	address: string | null;
	code: string | null;
	expiresAt: number;
	fromFile: boolean;
	pending: boolean;
	approved: boolean;
}

export interface Snapshot {
	clientVersion: string;
	me: Uuid;
	name: string;
	groups: Group[];
	listening: string | null;
	discoverableUntil: number | null;
	nearby: { id: Uuid; name: string; address: string; code: string }[];
	incoming: Offer[];
	outgoing: Offer[];
	error: string | null;
	notice: string | null;
}

type Settings = { binding: Binding; visible: boolean; checkUpdates: boolean };
export type Operation =
	| ({ type: 'create'; name: string } & Settings)
	| ({ type: 'settings'; group: Uuid } & Settings)
	| { type: 'select'; group: Uuid | null }
	| { type: 'forget'; group: Uuid }
	| { type: 'remove'; group: Uuid; peer: Uuid }
	| { type: 'discover'; binding: Binding | null }
	| { type: 'probe'; address: string }
	| { type: 'invite'; peer: Uuid; code: string }
	| { type: 'saveFile' | 'loadFile'; path: string }
	| { type: 'approve'; id: Uuid; code: string }
	| { type: 'cancel' | 'decline'; id: Uuid }
	| ({ type: 'accept'; id: Uuid } & Settings);

export const adapters = () => invoke<Adapter[]>('lan_adapters');
export const status = (initialize = false) => invoke<Snapshot | null>('lan_status', { initialize });
export const group = (operation: Operation) => invoke<Snapshot>('lan_group', { operation });
export const stockProfiles = (game: string) =>
	invoke<[string, number][]>('lan_stock_profiles', { game });
export const stockDraft = (game: string, name: string, pins: Record<string, Uuid>) =>
	invoke<Draft>('lan_stock_draft', { game, name, pins });

export interface Package {
	repositoryUuid: Uuid;
	packageUuid: Uuid;
	versionUuid: Uuid;
	game: string;
	name: string;
	version: string;
	sha256: string;
	fileSize: number;
}

export interface ProfileSummary {
	profileUuid: Uuid;
	revision: number;
	game: string;
	name: string;
	modCount: number;
}

export interface Catalog {
	schemaVersion: 1;
	repositoryUuid: Uuid;
	packages: Package[];
	profiles: ProfileSummary[];
}

export interface PublicMod {
	source: 'Thunderstore';
	packageUuid: Uuid;
	versionUuid: Uuid;
	fullName: string;
	enabled: boolean;
}

export type Selection = PublicMod | { source: 'LAN'; versionUuid: Uuid; enabled: boolean };
export type Entry = PublicMod | { source: 'LAN'; package: Package; enabled: boolean };

export interface Draft {
	game: string;
	name: string;
	mods: Selection[];
}

export interface Update {
	profileUuid: Uuid;
	expectedRevision: number;
}

export interface ConfigFile {
	path: string;
	fileSize: number;
	sha256: string;
}
export interface ConfigChoice {
	file: ConfigFile;
	included: boolean;
}
export type ConfigSource = { type: 'local'; profileId: number } | { type: 'stock'; name: string };
export interface ConfigSelection {
	source: ConfigSource | null;
	files: ConfigFile[];
}
export interface ConfigInstall {
	previousProfileId: number | null;
	paths: string[];
}
export const configFiles = (game: string, source: ConfigSource) =>
	invoke<{ files: ConfigChoice[]; skipped: number }>('lan_config_files', { game, source });

export interface Manifest {
	schemaVersion: 1 | 2;
	configs?: ConfigFile[];
	repositoryUuid: Uuid;
	profileUuid: Uuid;
	revision: number;
	name: string;
	game: string;
	mods: Entry[];
}

export interface Plan {
	previousRevision: number | null;
	nameChanged: boolean;
	orderChanged: boolean;
	manifest: Manifest;
	added: Uuid[];
	updated: Uuid[];
	removed: Uuid[];
	toggled: Uuid[];
	downloads: Package[];
	configDownloads: ConfigFile[];
	downloadBytes: number;
}

export const catalog = () => invoke<Catalog>('lan_catalog');
export const publishZip = (game: string, path: string) =>
	invoke<Package>('lan_publish_zip', { game, path });
export const draft = (profileId: number, pins: Record<string, Uuid> = {}) =>
	invoke<Draft>('lan_draft', { profileId, pins });
export const publishProfile = (
	draft: Draft,
	update: Update | null = null,
	configs: ConfigSelection | null = null
) => invoke<Manifest>('lan_publish_profile', { draft, update, configs });
export const profile = (profileUuid: Uuid, revision: number | null = null) =>
	invoke<Manifest>('lan_profile', { profileUuid, revision });
export type Origin = Pick<Manifest, 'repositoryUuid' | 'profileUuid' | 'revision'>;
export const origin = (profileId: number) => invoke<Origin | null>('lan_origin', { profileId });
export const subscriptions = () => invoke<Manifest[]>('lan_subscriptions');

function reference({ repositoryUuid, profileUuid, revision }: Manifest): Origin {
	return { repositoryUuid, profileUuid, revision };
}
export const deleteProfile = (profile: Manifest) =>
	invoke<void>('lan_delete_profile', { target: reference(profile) });
export const unsubscribe = (profile: Manifest) =>
	invoke<void>('lan_unsubscribe', { target: reference(profile) });

export interface DependencyIssue {
	dependency: string;
	requiredBy: string[];
	disabled: boolean;
	suggestion: Omit<PublicMod, 'source'> | null;
}
export interface DependencyReport {
	issues: DependencyIssue[];
	unchecked: number;
}
export const dependencyReport = (input: Draft | Manifest) =>
	invoke<DependencyReport>('lan_dependency_report', { input });

export interface Source {
	group: Uuid;
	peer: Uuid;
}
export const browse = (source: Source) => invoke<Catalog>('lan_browse', { ...source });
export const fetchPackage = (source: Source, pkg: Package) =>
	invoke<string>('lan_fetch', { ...source, package: pkg });
export const preview = (source: Source, profileUuid: Uuid) =>
	invoke<Plan>('lan_preview', { ...source, profileUuid });
export const pull = (source: Source, reviewed: Manifest) =>
	invoke<Plan>('lan_pull', { ...source, reviewed });
export const installCopy = (
	reviewed: Manifest,
	targetName: string,
	configs: ConfigInstall | null = null
) => invoke<number>('lan_install_copy', { reviewed, targetName, configs });

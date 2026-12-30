/**
 * Platform-agnostic transport layer for WingDrive client
 * Uses Bun APIs for Unix sockets and Tauri invoke for browser
 */

import { DEFAULT_EVENT_SUBSCRIPTION } from "./event-filter";
import type { WingPath } from "./generated/types";

export interface EventFilter {
	library_id?: string;
	job_id?: string;
	device_id?: string;
	resource_type?: string;
	path_scope?: WingPath;
	include_descendants?: boolean;
}

export interface SubscriptionOptions {
	event_types?: string[];
	filter?: EventFilter;
}

export interface Transport {
	sendRequest(request: any): Promise<any>;
	subscribe(
		callback: (event: any) => void,
		options?: SubscriptionOptions,
	): Promise<() => void>;
}

/**
 * Tauri transport using IPC invoke
 * This works in the browser (Tauri webview)
 */
export class TauriTransport implements Transport {
	private invoke: (cmd: string, args?: any) => Promise<any>;
	private listen: (
		event: string,
		handler: (event: any) => void,
	) => Promise<() => void>;

	constructor(
		invoke: (cmd: string, args?: any) => Promise<any>,
		listen: (
			event: string,
			handler: (event: any) => void,
		) => Promise<() => void>,
	) {
		this.invoke = invoke;
		this.listen = listen;
	}

	async sendRequest(request: any): Promise<any> {
		const response = await this.invoke("daemon_request", { request });
		return response;
	}

	/**
	 * Opens a daemon event stream for this window.
	 *
	 * Each subscription gets its own event channel, delivered only to the
	 * calling window, so a callback sees only the events its filter asked
	 * for. When the stream ends without being cancelled (daemon restart,
	 * dropped connection), the subscription reopens with backoff until the
	 * caller unsubscribes. The events in between are lost, so a caller that
	 * asked for `Refresh` gets one as soon as the daemon has it back.
	 */
	async subscribe(
		callback: (event: any) => void,
		options?: SubscriptionOptions,
	): Promise<() => void> {
		const channel = `core-event:${newChannelId()}`;
		const eventTypes: string[] = options?.event_types ?? DEFAULT_EVENT_SUBSCRIPTION;
		const args = { eventTypes, filter: options?.filter ?? null, channel };

		let disposed = false;
		let subscriptionId: unknown = null;
		let retry: ReturnType<typeof setTimeout> | null = null;
		let attempt = 0;
		let gap = false;

		// Listen FIRST so buffered events replayed by the daemon are not lost.
		const unlistenEvents = await this.listen(channel, (tauriEvent: any) => {
			attempt = 0;
			callback(tauriEvent.payload);
		});
		const unlisteners = [unlistenEvents];
		const unlisten = () => {
			for (const stop of unlisteners) stop();
		};

		const open = async () => {
			subscriptionId = await this.invoke("subscribe_to_events", args);
		};

		const reopen = () => {
			gap = true;
			if (disposed || retry) return;
			const delay = resubscribeDelay(attempt);
			attempt += 1;
			retry = setTimeout(async () => {
				retry = null;
				if (disposed) return;
				try {
					await open();
				} catch {
					reopen();
				}
			}, delay);
		};

		// The command returns before the shell has reached the daemon. Only this
		// message says that the subscription is in place.
		const confirmed = () => {
			attempt = 0;
			if (!gap) return;
			gap = false;
			if (eventTypes.includes("Refresh")) callback("Refresh");
		};

		try {
			unlisteners.push(await this.listen(`${channel}:closed`, reopen));
			unlisteners.push(await this.listen(`${channel}:subscribed`, confirmed));
			await open();
		} catch (e) {
			unlisten();
			throw e;
		}

		return async () => {
			disposed = true;
			if (retry) clearTimeout(retry);
			unlisten();
			try {
				await this.invoke("unsubscribe_from_events", { subscriptionId });
			} catch {
				// The stream already ended on its own; nothing is left to cancel.
			}
		};
	}
}

const RESUBSCRIBE_BASE_DELAY_MS = 500;
const RESUBSCRIBE_MAX_DELAY_MS = 15_000;

/** How long to wait before an attempt to get a lost event stream back. */
const resubscribeDelay = (attempt: number) =>
	Math.min(RESUBSCRIBE_MAX_DELAY_MS, RESUBSCRIBE_BASE_DELAY_MS * 2 ** attempt);

function newChannelId(): string {
	return typeof crypto !== "undefined" && "randomUUID" in crypto
		? crypto.randomUUID()
		: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
}

/** Where a line-delimited JSON socket connects: a TCP address or a Unix socket path. */
type SocketTarget = { hostname: string; port: number } | { unix: string };

/**
 * Line-delimited JSON over a Bun socket, shared by the TCP and Unix socket
 * transports. Each request is one JSON line and its response is the first
 * line the daemon writes back.
 */
abstract class LineSocketTransport implements Transport {
	protected abstract target(): SocketTarget;

	protected abstract readonly logPrefix: string;

	async sendRequest(request: any): Promise<any> {
		const target = this.target();

		return new Promise((resolve, reject) => {
			let buffer = "";

			// @ts-ignore - Bun global
			Bun.connect({
				...target,
				socket: {
					data(socket: any, data: any) {
						buffer += new TextDecoder().decode(data);

						const newlineIndex = buffer.indexOf("\n");
						if (newlineIndex !== -1) {
							const line = buffer.slice(0, newlineIndex).trim();
							socket.end();
							try {
								resolve(JSON.parse(line));
							} catch (e) {
								reject(e);
							}
						}
					},
					open(socket: any) {
						const requestLine = JSON.stringify(request) + "\n";
						socket.write(requestLine);
					},
					error(_socket: any, error: Error) {
						reject(error);
					},
					connectError(_socket: any, error: Error) {
						reject(error);
					},
					close(_socket: any) {
						if (buffer && !buffer.includes("\n")) {
							reject(new Error("Connection closed without complete response"));
						}
					},
				},
				// A refused connection rejects here, not in the socket handlers;
				// without this the request would never settle.
			}).catch(reject);
		});
	}

	async subscribe(
		callback: (event: any) => void,
		options?: SubscriptionOptions,
	): Promise<() => void> {
		const target = this.target();
		const logPrefix = this.logPrefix;

		let socketInstance: any = null;
		let buffer = "";

		// Subscribe to relevant events
		const subscribeRequest = {
			Subscribe: {
				event_types: options?.event_types ?? DEFAULT_EVENT_SUBSCRIPTION,
				filter: options?.filter ?? null,
			},
		};

		// @ts-ignore - Bun global
		socketInstance = await Bun.connect({
			...target,
			socket: {
				data(_socket: any, data: any) {
					buffer += new TextDecoder().decode(data);

					let newlineIndex: number;
					while ((newlineIndex = buffer.indexOf("\n")) !== -1) {
						const line = buffer.slice(0, newlineIndex).trim();
						buffer = buffer.slice(newlineIndex + 1);

						if (line) {
							try {
								const response = JSON.parse(line);

								// Handle DaemonResponse variants
								if (response === "Subscribed" || response.Subscribed !== undefined) {
									// Subscription acknowledgment, don't forward
								} else if (response.Event) {
									// Event message, forward to callback
									callback(response.Event);
								} else if (response.LogMessage) {
									// Log message, forward to callback
									callback(response.LogMessage);
								} else {
									console.warn(
										`[${logPrefix}] Unexpected response:`,
										response,
									);
								}
							} catch (e) {
								console.error(`[${logPrefix}] Parse error:`, e);
							}
						}
					}
				},
				open(socket: any) {
					// Send subscription request once connected
					socket.write(JSON.stringify(subscribeRequest) + "\n");
				},
				error(_socket: any, error: Error) {
					console.error(`[${logPrefix}] Socket error:`, error);
				},
				close(_socket: any) {
					console.log(`[${logPrefix}] Connection closed`);
				},
			},
		});

		// Return unsubscribe function
		return () => {
			if (socketInstance) {
				socketInstance.end();
			}
		};
	}
}

/**
 * TCP socket transport for Bun/Node environments
 * Connects to daemon via TCP (e.g., "127.0.0.1:6969")
 */
export class TcpSocketTransport extends LineSocketTransport {
	protected readonly logPrefix = "TcpSocketTransport";

	constructor(private socketAddr: string) {
		super();
	}

	protected target(): SocketTarget {
		const [hostname, portStr] = this.socketAddr.split(":");
		return { hostname, port: parseInt(portStr, 10) };
	}
}

/** A subscription as wing-server passes it to the daemon. */
interface StreamSubscription {
	id: number;
	event_types: string[];
	filter: EventFilter | null;
}

/**
 * HTTP transport for browser environments talking to wing-server.
 *
 * RPC requests are POSTed to `${baseUrl}/rpc` as JSON. Events arrive over one
 * EventSource on `${baseUrl}/events/stream`, whatever the number of
 * subscriptions: browsers cap HTTP/1.1 connections at 6 per origin, and one
 * stream per subscription would leave none for RPC. The first message names the
 * stream. The transport then POSTs the filters of its subscribers to
 * `${baseUrl}/events/stream/{id}`, and the daemon sends an event only if one of
 * them matches, with the ids of those that do.
 *
 * The events of a time without a stream are lost. Once the daemon has the
 * filters again, every subscriber that asked for `Refresh` gets one.
 */
export class HttpTransport implements Transport {
	private baseUrl: string;
	private source: EventSource | null = null;
	/** Set once the stream has said its name; a reconnected stream has a new one. */
	private streamId: string | null = null;
	private subscribers = new Map<
		number,
		{ subscription: StreamSubscription; callback: (event: any) => void }
	>();
	private nextId = 1;
	private registering = false;
	/** The subscribers changed since the last list that wing-server took. */
	private changed = false;
	/** Events may be lost, because the stream broke or a list was refused, and no `Refresh` said so yet. */
	private gap = false;
	private reopening: ReturnType<typeof setTimeout> | null = null;
	private attempt = 0;

	constructor(baseUrl: string = "") {
		// Strip trailing slash so `${baseUrl}/rpc` is well-formed.
		this.baseUrl = baseUrl.replace(/\/$/, "");
	}

	async sendRequest(request: any): Promise<any> {
		const response = await fetch(`${this.baseUrl}/rpc`, {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(request),
		});

		if (!response.ok) {
			const text = await response.text().catch(() => "");
			throw new Error(
				`RPC ${response.status} ${response.statusText}${text ? `: ${text}` : ""}`,
			);
		}

		return await response.json();
	}

	async subscribe(
		callback: (event: any) => void,
		options?: SubscriptionOptions,
	): Promise<() => void> {
		const id = this.nextId++;
		this.subscribers.set(id, {
			subscription: {
				id,
				event_types: options?.event_types ?? DEFAULT_EVENT_SUBSCRIPTION,
				filter: options?.filter ?? null,
			},
			callback,
		});
		this.openStream();
		this.register();

		return () => {
			if (!this.subscribers.delete(id)) return;
			if (this.subscribers.size === 0) {
				if (this.reopening) clearTimeout(this.reopening);
				this.reopening = null;
				this.source?.close();
				this.source = null;
				this.streamId = null;
				this.gap = false;
				this.attempt = 0;
			} else {
				this.register();
			}
		};
	}

	private deliver(id: number, event: any) {
		try {
			this.subscribers.get(id)?.callback(event);
		} catch (err) {
			console.error("[HttpTransport] Subscriber callback threw:", err);
		}
	}

	private openStream() {
		if (this.source || this.reopening) return;

		const source = new EventSource(`${this.baseUrl}/events/stream`);

		source.onmessage = (e) => {
			let message: any;
			try {
				message = JSON.parse(e.data);
			} catch (err) {
				console.error("[HttpTransport] Failed to parse SSE event:", err);
				return;
			}

			if (message?.Stream) {
				this.streamId = message.Stream.id;
				this.attempt = 0;
				this.register();
			} else if (message?.SubscriptionEvent) {
				const { subscriptions, event } = message.SubscriptionEvent;
				for (const id of subscriptions) this.deliver(id, event);
			}
		};

		source.onerror = (e) => {
			if (this.source !== source) return;
			console.warn("[HttpTransport] SSE connection error", e);
			// The next stream knows no subscription until it has said its name.
			this.streamId = null;
			this.gap = true;
			// EventSource tries again by itself after a network error, but not after
			// a reply other than 200, such as the 502 of a proxy during a restart.
			if (source.readyState !== EventSource.CLOSED) return;
			this.source = null;
			this.reopening = setTimeout(() => {
				this.reopening = null;
				this.openStream();
			}, resubscribeDelay(this.attempt));
			this.attempt += 1;
		};

		this.source = source;
	}

	/**
	 * Sends the whole list of subscriptions, one request at a time.
	 *
	 * Opening a folder drops some subscriptions and adds others in one turn, so
	 * the list waits for the end of the turn. A list is complete by itself: the
	 * order of two of them would matter, so the next one waits for the last.
	 */
	private register() {
		this.changed = true;
		if (this.registering) return;
		this.registering = true;
		void this.sendSubscriptions();
	}

	private async sendSubscriptions() {
		let attempt = 0;
		await Promise.resolve();
		while (this.changed && this.streamId) {
			const stream = this.streamId;
			this.changed = false;
			const taken = await fetch(`${this.baseUrl}/events/stream/${stream}`, {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify(
					Array.from(this.subscribers.values(), ({ subscription }) => subscription),
				),
			}).then(
				(response) => response.ok,
				() => false,
			);
			if (taken) {
				attempt = 0;
				if (this.gap && this.streamId === stream) {
					this.gap = false;
					for (const [id, { subscription }] of [...this.subscribers]) {
						if (subscription.event_types.includes("Refresh")) this.deliver(id, "Refresh");
					}
				}
				continue;
			}
			this.changed = true;
			// The daemon keeps events for five seconds only, and the next try can be later.
			this.gap = true;
			// A stream that wing-server does not know is about to end; its successor registers anew.
			if (this.streamId !== stream) continue;
			await new Promise((resolve) => setTimeout(resolve, resubscribeDelay(attempt)));
			attempt += 1;
		}
		// In the same turn as the last look at `changed`, so that no change falls in between.
		this.registering = false;
	}
}

/**
 * Unix socket transport for Bun/Node environments
 * Note: This won't work in browser, use TauriTransport instead
 */
export class UnixSocketTransport extends LineSocketTransport {
	protected readonly logPrefix = "UnixSocketTransport";

	constructor(private socketPath: string) {
		super();
	}

	protected target(): SocketTarget {
		return { unix: this.socketPath };
	}
}

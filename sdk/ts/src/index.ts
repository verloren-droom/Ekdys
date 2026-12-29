/** Plugin declarations and validation; the host remains the authorization authority. */
import type { JsonValue } from "./json.js";
import { load, size } from "./resources.js";

export * as widgets from "./widgets.js";
export * as attachments from "./attachments.js";
export * as storage from "./storage.js";
export * as events from "./events.js";
export * as peers from "./peers.js";
export * as clipboard from "./clipboard-api.js";
export * as media from "./media-api.js";
export * as plugins from "./plugins.js";
export * as locales from "./locale.js";
export type { RecordTransferOptions } from "./transfer.js";
export type { InputSelection } from "./event-input.js";
export type { ResourceLoadOptions } from "./resources.js";

/** Read a resource or byte range, optionally decoded as strict UTF-8. */
export const resources = { load, size } as const;
export type PluginResources = typeof resources;

export {
  MediaValidationError,
  type MediaPlayer, type MediaPreviewOptions, type MediaPreview, type MediaHandler, type MediaProfile,
} from "./media.js";
export {
  EventCallError,
  type EventRoute, type EventInputRequest, type EventReceipt, type EventTransport,
} from "./event-client.js";

export {
  MAX_PEER_BYTES, PeerError, type PeerRequest, type PeerOptions, type PeerClient, type PeerExchange,
  type WorkerPeerOptions, type WorkerPeerExchange,
} from "./peer.js";

export {
  MAX_CLIPBOARD_TEXT_BYTES,
  ClipboardValidationError,
  ClipboardError,
  type ClipboardRequestOptions,
  type ClipboardRequest,
  type ClipboardResult,
  type ClipboardClient,
  type ClipboardExchange,
  type ClipboardErrorCode,
} from "./clipboard.js";

export {
  MAX_JSON_BYTES,
  MAX_JSON_DEPTH,
  ValidationError,
  parseJsonValue,
  type JsonValue,
} from "./json.js";
export {
  API_VERSION,
  MANIFEST_VERSION,
  MAX_MANIFEST_BYTES,
  RESOURCE_BLOCK_BYTES,
  CAPABILITIES,
  DEVICE_OPERATIONS,
  type DeviceOperation,
  type Capability,
  type PermissionRequest,
  type PluginDependency,
  type PluginManifest,
  type PluginResource,
} from "./manifest.js";
export {
  type PluginApiExport,
  type PluginApiField,
  type PluginApiFields,
  type PluginApiHandler,
  type PluginApiInput,
  type PluginApiOutput,
  type PluginApiScope,
  type PluginApiSelection,
} from "./plugin-api.js";
export {
  MAX_CONTRIBUTIONS,
  type PluginContribution,
  type ExtensionRegistration,
} from "./contribution.js";
export { displayTitle as isDisplayTitle, utf8Bytes, validUnicode as isValidUnicode } from "./validation.js";
export type { Localization } from "./locale.js";
export { type MessageKey, type WidgetMessage, type WidgetText, type WidgetTextField } from "./widget-text.js";

export {
  type WidgetAttachmentItem,
  type AttachmentPosition,
  type AttachmentPageOptions,
  WIDGET_ATTACHMENT_PART_CHARS,
  MAX_WIDGET_ATTACHMENT_COUNT,
  SMALL_WIDGET_ATTACHMENT_BYTES,
  WIDGET_ATTACHMENT_PAGE_PARTS,
} from "./attachment.js";
export {
  WIDGET_VERSION,
  MAX_WIDGET_ITEMS,
  MAX_WIDGET_LIST_VIEW_BYTES,
  type WidgetAttachments,
  WidgetValidationError,
  type WidgetAction,
  type WidgetActionIcon,
  type WidgetTextInput,
  type WidgetListItem,
  type WidgetQuote,
  type WidgetQuoteSelection,
  type WidgetNavigation,
  type WidgetView,
  type WidgetLocalization,
  type WidgetStatusItem,
  type WidgetStatusIcon,
  type WidgetBadge,
  type WidgetSetting,
  type WidgetDialog,
  type WidgetSnapshot,
  type WidgetOutput,
  type WidgetFrame,
  type WidgetInput,
  type DeviceResult,
  type WidgetHandler,
} from "./widget.js";
export {
  EventValidationError,
  type EventView,
  type AppEvent,
  type AppInput,
  type AppOutput,
  type AppHandler,
  type ExtensionEvent,
  type ExtensionInvocation,
  type ExtensionHandler,
  type EventKey,
  type EventRequestOptions,
  type EventPublicationRequest,
  type EventLookupRequest,
  type EventPublicationInput,
  type PublishedEvent,
  type EventPublicationHandler,
  type EventResult,
} from "./event.js";
export {
  MAX_DATA_VALUE_BYTES,
  MAX_RECORD_BYTES,
  MAX_RECORD_RANGE_BYTES,
  DataValidationError,
  type DataRequest,
  type DataInput,
  type DataRevision,
  type StorageAction,
  type StorageTransform,
  type DataHandler,
  type ManagementDirectory,
  type ManagementDescription,
  type DataRangeResult,
  type DataFailureResult,
  type DataResult,
} from "./data.js";
export {
  RecordDownloadError,
  type RecordRangeRequest,
  type RecordRangeExchange,
  type RecordDownload,
} from "./record-download.js";
export {
  MAX_RECORD_UPLOAD_CHUNK_BYTES,
  RecordUploadValidationError,
  RecordUploadError,
  type RecordUploadRequest,
  type RecordUploadExchange,
  type RecordUpload,
  type UploadRequestOptions,
  type RecordUploadResult,
} from "./record-upload.js";

export interface PluginAction {
  capability: "host.echo" | "host.status";
  payload: JsonValue;
}

/** Synchronous echo/status probe handler for the local CLI entry.
 * Application and extension handlers use AppHandler/ExtensionHandler instead.
 * Returning an action requests host execution; it does not confer a capability.
 * Promise/async handlers are not part of this API.
 */
export type PluginHandler = (input: JsonValue) => PluginAction;

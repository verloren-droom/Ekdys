/** Plugin declarations and validation; the host remains the authorization authority. */
import type { JsonValue } from "./json.js";
export type { InputSelection } from "./event-input.js";
export { resources, type PluginResources } from "./resources.js";
export {
  createMediaPreview, parseMediaPreview, MediaValidationError,
  type MediaPreview, type MediaHandler, type MediaProfile,
} from "./media.js";
export {
  createEventClient, EventCallError,
  type EventRoute, type EventInputRequest, type EventReceipt, type EventTransport,
} from "./event-client.js";

export {
  MAX_PEER_BYTES, PeerError, createPeerClient, createWorkerPeerClient, createPeerRequest,
  parsePeerRequest, validatePeerRequest, decodePeerRequest, parsePeerResult,
  type PeerRequest, type PeerOptions, type PeerClient, type PeerExchange, type WorkerPeerExchange,
} from "./peer.js";

export {
  MAX_CLIPBOARD_TEXT_BYTES,
  ClipboardValidationError,
  ClipboardError,
  createClipboardClient,
  createClipboardRead,
  createClipboardWrite,
  parseClipboardRequest,
  parseClipboardResult,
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
  MAX_PLUGIN_RESOURCES,
  MAX_RESOURCE_BYTES,
  MAX_RESOURCES_BYTES,
  CAPABILITIES,
  DEVICE_OPERATIONS,
  type DeviceOperation,
  parseManifest,
  type Capability,
  type PermissionRequest,
  type PluginDependency,
  type PluginManifest,
  type PluginResource,
} from "./manifest.js";
export {
  createPluginApiRequest,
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
  createExtensionHandler,
  type PluginContribution,
  type ExtensionRegistration,
} from "./contribution.js";
export { displayTitle, utf8Bytes, validUnicode } from "./validation.js";
export { isLocaleTag, matchLocale, type Localization } from "./locale.js";
export { localizeWidget, type MessageKey, type WidgetMessage, type WidgetText, type WidgetTextField } from "./widget-text.js";

export {
  WIDGET_ATTACHMENT_PART_CHARS,
  MAX_WIDGET_ATTACHMENT_COUNT,
  SMALL_WIDGET_ATTACHMENT_BYTES,
  WIDGET_ATTACHMENT_PAGE_PARTS,
  attachmentPageParts,
  attachmentPartCount,
  isAttachmentPart,
  parseAttachmentPage,
  validateAttachmentPageParts,
} from "./attachment.js";
export {
  WIDGET_VERSION,
  MAX_WIDGET_ITEMS,
  MAX_WIDGET_LIST_VIEW_BYTES,
  type WidgetAttachments,
  WidgetValidationError,
  parseWidgetSnapshot,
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
  type WidgetInput,
  type DeviceResult,
  type WidgetHandler,
} from "./widget.js";
export {
  EventValidationError,
  parseEventView,
  createEventPublication,
  createEventLookup,
  parsePublishedEvent,
  parseEventResult,
  type EventView,
  type AppEvent,
  type AppInput,
  type AppOutput,
  type AppHandler,
  type ExtensionEvent,
  type ExtensionInvocation,
  type ExtensionHandler,
  type EventKey,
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
  createDataRequest,
  parseStorageAction,
  parseDataResult,
  parseRecordRangeResult,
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
  downloadRecord,
  type RecordRangeRequest,
  type RecordRangeExchange,
  type RecordDownload,
  type RecordDownloadOptions,
} from "./record-download.js";
export {
  MAX_RECORD_UPLOAD_CHUNK_BYTES,
  RecordUploadValidationError,
  RecordUploadError,
  createRecordUploadBeginRequest,
  createRecordUploadAppendRequest,
  createRecordUploadCancelRequest,
  parseRecordUploadResult,
  uploadRecord,
  type RecordUploadRequest,
  type RecordUploadExchange,
  type RecordUpload,
  type RecordUploadOptions,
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

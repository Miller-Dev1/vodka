/* LOCAL VR EXPERIMENT: a small OpenXR bridge for `src/vr.rs`.
 *
 * One session on the game's D3D12 device, driven from one thread (the VR
 * thread). The loader (openxr_loader.dll) is loaded at run time from beside
 * the runner, so a PC without it (or without a headset) only fails here and
 * the game runs as before. Written in C against the official headers so that
 * every structure's layout is the one the runtime expects.
 */
#define WIN32_LEAN_AND_MEAN
#define COBJMACROS
#include <windows.h>
#include <d3d12.h>
#include <stdio.h>
#include <string.h>

#define XR_NO_PROTOTYPES
#define XR_USE_PLATFORM_WIN32
#define XR_USE_GRAPHICS_API_D3D12
#include "openxr/openxr.h"
#include "openxr/openxr_platform.h"

#define FN(name) static PFN_##name p_##name
FN(xrGetInstanceProcAddr);
FN(xrCreateInstance);
FN(xrDestroyInstance);
FN(xrGetInstanceProperties);
FN(xrGetSystem);
FN(xrGetSystemProperties);
FN(xrCreateSession);
FN(xrDestroySession);
FN(xrBeginSession);
FN(xrEndSession);
FN(xrRequestExitSession);
FN(xrPollEvent);
FN(xrCreateReferenceSpace);
FN(xrDestroySpace);
FN(xrLocateSpace);
FN(xrEnumerateSwapchainFormats);
FN(xrCreateSwapchain);
FN(xrDestroySwapchain);
FN(xrEnumerateSwapchainImages);
FN(xrAcquireSwapchainImage);
FN(xrWaitSwapchainImage);
FN(xrReleaseSwapchainImage);
FN(xrWaitFrame);
FN(xrBeginFrame);
FN(xrEndFrame);
FN(xrGetD3D12GraphicsRequirementsKHR);

static HMODULE loader;
static XrInstance instance = XR_NULL_HANDLE;
static XrSystemId system_id = XR_NULL_SYSTEM_ID;
static XrSession session = XR_NULL_HANDLE;
static XrSpace local_space = XR_NULL_HANDLE, view_space = XR_NULL_HANDLE;
static XrSwapchain chain = XR_NULL_HANDLE;
static int running, quitting, frame_begun;
static char message[512];

/* The last thing that went wrong, for the log. */
const char *xrb_error(void) { return message; }

static int failed(XrResult r, const char *what) {
    if (XR_SUCCEEDED(r)) return 0;
    snprintf(message, sizeof message, "%s failed (XrResult %d)", what, (int)r);
    return 1;
}
#define CHECK(call) if (failed((call), #call)) return 0

static int load(void) {
    if (p_xrGetInstanceProcAddr) return 1;
    wchar_t path[MAX_PATH];
    DWORD n = GetModuleFileNameW(NULL, path, MAX_PATH);
    if (n > 0 && n < MAX_PATH) {
        wchar_t *slash = wcsrchr(path, L'\\');
        if (slash && (size_t)(slash - path) + 20 < MAX_PATH) {
            wcscpy(slash + 1, L"openxr_loader.dll");
            loader = LoadLibraryW(path);
        }
    }
    if (!loader) loader = LoadLibraryW(L"openxr_loader.dll");
    if (!loader) {
        snprintf(message, sizeof message, "openxr_loader.dll not found beside larp.exe (error %lu)", GetLastError());
        return 0;
    }
    p_xrGetInstanceProcAddr = (PFN_xrGetInstanceProcAddr)(void *)GetProcAddress(loader, "xrGetInstanceProcAddr");
    if (!p_xrGetInstanceProcAddr) {
        snprintf(message, sizeof message, "openxr_loader.dll has no xrGetInstanceProcAddr");
        return 0;
    }
    return 1;
}

#define GET(name) CHECK(p_xrGetInstanceProcAddr(instance, #name, (PFN_xrVoidFunction *)&p_##name))

/* Instance, system and the D3D12 requirements. Returns 1 and the adapter
 * the runtime wants (LUID parts) and its minimum feature level; 0 with
 * `xrb_error` set (no runtime, no headset, ...). */
int xrb_instance(uint32_t *luid_low, int32_t *luid_high, int32_t *min_level, char *runtime, int runtime_len) {
    if (!load()) return 0;
    if (instance == XR_NULL_HANDLE) {
        GET(xrCreateInstance);
        const char *extensions[] = {XR_KHR_D3D12_ENABLE_EXTENSION_NAME};
        XrInstanceCreateInfo info = {XR_TYPE_INSTANCE_CREATE_INFO};
        strcpy(info.applicationInfo.applicationName, "LarpCity VR experiment");
        info.applicationInfo.applicationVersion = 1;
        strcpy(info.applicationInfo.engineName, "larp");
        info.applicationInfo.apiVersion = XR_API_VERSION_1_0;
        info.enabledExtensionCount = 1;
        info.enabledExtensionNames = extensions;
        CHECK(p_xrCreateInstance(&info, &instance));
        GET(xrDestroyInstance);
        GET(xrGetInstanceProperties);
        GET(xrGetSystem);
        GET(xrGetSystemProperties);
        GET(xrCreateSession);
        GET(xrDestroySession);
        GET(xrBeginSession);
        GET(xrEndSession);
        GET(xrRequestExitSession);
        GET(xrPollEvent);
        GET(xrCreateReferenceSpace);
        GET(xrDestroySpace);
        GET(xrLocateSpace);
        GET(xrEnumerateSwapchainFormats);
        GET(xrCreateSwapchain);
        GET(xrDestroySwapchain);
        GET(xrEnumerateSwapchainImages);
        GET(xrAcquireSwapchainImage);
        GET(xrWaitSwapchainImage);
        GET(xrReleaseSwapchainImage);
        GET(xrWaitFrame);
        GET(xrBeginFrame);
        GET(xrEndFrame);
        GET(xrGetD3D12GraphicsRequirementsKHR);
    }
    XrInstanceProperties props = {XR_TYPE_INSTANCE_PROPERTIES};
    if (XR_SUCCEEDED(p_xrGetInstanceProperties(instance, &props)) && runtime && runtime_len > 0)
        snprintf(runtime, runtime_len, "%s %u.%u.%u", props.runtimeName, XR_VERSION_MAJOR(props.runtimeVersion),
                 XR_VERSION_MINOR(props.runtimeVersion), XR_VERSION_PATCH(props.runtimeVersion));
    XrSystemGetInfo get = {XR_TYPE_SYSTEM_GET_INFO};
    get.formFactor = XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY;
    CHECK(p_xrGetSystem(instance, &get, &system_id));
    XrGraphicsRequirementsD3D12KHR req = {XR_TYPE_GRAPHICS_REQUIREMENTS_D3D12_KHR};
    CHECK(p_xrGetD3D12GraphicsRequirementsKHR(instance, system_id, &req));
    *luid_low = req.adapterLuid.LowPart;
    *luid_high = req.adapterLuid.HighPart;
    *min_level = (int32_t)req.minFeatureLevel;
    return 1;
}

/* The headset's name, after `xrb_instance`. */
int xrb_system_name(char *out, int len) {
    XrSystemProperties props = {XR_TYPE_SYSTEM_PROPERTIES};
    if (failed(p_xrGetSystemProperties(instance, system_id, &props), "xrGetSystemProperties")) return 0;
    snprintf(out, len, "%s", props.systemName);
    return 1;
}

/* The session on `device` and `queue` (both borrowed), with a LOCAL and a
 * VIEW space. */
int xrb_session(void *device, void *queue) {
    XrGraphicsBindingD3D12KHR binding = {XR_TYPE_GRAPHICS_BINDING_D3D12_KHR};
    binding.device = (ID3D12Device *)device;
    binding.queue = (ID3D12CommandQueue *)queue;
    XrSessionCreateInfo info = {XR_TYPE_SESSION_CREATE_INFO};
    info.next = &binding;
    info.systemId = system_id;
    CHECK(p_xrCreateSession(instance, &info, &session));
    XrReferenceSpaceCreateInfo space = {XR_TYPE_REFERENCE_SPACE_CREATE_INFO};
    space.poseInReferenceSpace.orientation.w = 1.0f;
    space.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_LOCAL;
    CHECK(p_xrCreateReferenceSpace(session, &space, &local_space));
    space.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_VIEW;
    CHECK(p_xrCreateReferenceSpace(session, &space, &view_space));
    running = quitting = frame_begun = 0;
    return 1;
}

/* Up to `cap` of the runtime's swapchain formats (DXGI values): the count. */
int xrb_formats(int64_t *out, int cap) {
    uint32_t n = 0;
    if (failed(p_xrEnumerateSwapchainFormats(session, (uint32_t)cap, &n, out), "xrEnumerateSwapchainFormats")) return 0;
    return (int)n;
}

void xrb_drop_swapchain(void) {
    if (chain != XR_NULL_HANDLE) p_xrDestroySwapchain(chain);
    chain = XR_NULL_HANDLE;
}

/* A colour swapchain of `format`, `width`×`height`, one layer, that can be
 * copied into. Its images (borrowed ID3D12Resource pointers) go to
 * `images`: the count, 0 on failure. */
int xrb_swapchain(int64_t format, uint32_t width, uint32_t height, void **images, int cap) {
    xrb_drop_swapchain();
    XrSwapchainCreateInfo info = {XR_TYPE_SWAPCHAIN_CREATE_INFO};
    info.usageFlags = XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT | XR_SWAPCHAIN_USAGE_TRANSFER_DST_BIT;
    info.format = format;
    info.sampleCount = 1;
    info.width = width;
    info.height = height;
    info.faceCount = 1;
    info.arraySize = 1;
    info.mipCount = 1;
    if (failed(p_xrCreateSwapchain(session, &info, &chain), "xrCreateSwapchain")) return 0;
    XrSwapchainImageD3D12KHR got[8];
    for (int i = 0; i < 8; i++) {
        got[i].type = XR_TYPE_SWAPCHAIN_IMAGE_D3D12_KHR;
        got[i].next = NULL;
        got[i].texture = NULL;
    }
    uint32_t n = 0;
    if (failed(p_xrEnumerateSwapchainImages(chain, 8, &n, (XrSwapchainImageBaseHeader *)got), "xrEnumerateSwapchainImages")) {
        xrb_drop_swapchain();
        return 0;
    }
    if ((int)n > cap) n = (uint32_t)cap;
    for (uint32_t i = 0; i < n; i++) images[i] = got[i].texture;
    return (int)n;
}

/* Session events. Sets `*is_running` (frames may be submitted), sets
 * `*space_changed` if the user recentred (LOCAL moved), and returns 0 once
 * the session is ending for good (exit, loss). */
int xrb_poll(int *is_running, int *space_changed) {
    XrEventDataBuffer event;
    *space_changed = 0;
    for (;;) {
        event.type = XR_TYPE_EVENT_DATA_BUFFER;
        event.next = NULL;
        XrResult r = p_xrPollEvent(instance, &event);
        if (r == XR_EVENT_UNAVAILABLE) break;
        if (failed(r, "xrPollEvent")) {
            quitting = 1;
            break;
        }
        if (event.type == XR_TYPE_EVENT_DATA_INSTANCE_LOSS_PENDING) {
            snprintf(message, sizeof message, "the OpenXR runtime is going away (instance loss pending)");
            quitting = 1;
        } else if (event.type == XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING) {
            *space_changed = 1;
        } else if (event.type == XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED) {
            XrEventDataSessionStateChanged *changed = (XrEventDataSessionStateChanged *)&event;
            switch (changed->state) {
            case XR_SESSION_STATE_READY: {
                XrSessionBeginInfo begin = {XR_TYPE_SESSION_BEGIN_INFO};
                begin.primaryViewConfigurationType = XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO;
                if (!failed(p_xrBeginSession(session, &begin), "xrBeginSession")) running = 1;
                else quitting = 1;
                break;
            }
            case XR_SESSION_STATE_STOPPING:
                p_xrEndSession(session);
                running = 0;
                break;
            case XR_SESSION_STATE_EXITING:
            case XR_SESSION_STATE_LOSS_PENDING:
                snprintf(message, sizeof message, "the session ended (state %d)", (int)changed->state);
                running = 0;
                quitting = 1;
                break;
            default:
                break;
            }
        }
    }
    *is_running = running;
    return !quitting;
}

/* Waits for and begins a frame. `pose` gets the head (VIEW in LOCAL) at the
 * predicted display time: orientation x y z w, then position x y z, and
 * `*pose_valid` whether both were tracked. Returns 1 when the frame was
 * begun (always end it with `xrb_end`), 0 on failure. */
int xrb_wait(int64_t *display_time, int *should_render, float pose[7], int *pose_valid) {
    XrFrameWaitInfo wait = {XR_TYPE_FRAME_WAIT_INFO};
    XrFrameState state = {XR_TYPE_FRAME_STATE};
    CHECK(p_xrWaitFrame(session, &wait, &state));
    XrFrameBeginInfo begin = {XR_TYPE_FRAME_BEGIN_INFO};
    XrResult r = p_xrBeginFrame(session, &begin);
    if (failed(r, "xrBeginFrame")) return 0;
    frame_begun = 1;
    *display_time = state.predictedDisplayTime;
    *should_render = state.shouldRender ? 1 : 0;
    XrSpaceLocation where = {XR_TYPE_SPACE_LOCATION};
    *pose_valid = 0;
    if (XR_SUCCEEDED(p_xrLocateSpace(view_space, local_space, state.predictedDisplayTime, &where))) {
        const XrSpaceLocationFlags need = XR_SPACE_LOCATION_ORIENTATION_VALID_BIT | XR_SPACE_LOCATION_POSITION_VALID_BIT;
        *pose_valid = (where.locationFlags & need) == need;
        pose[0] = where.pose.orientation.x;
        pose[1] = where.pose.orientation.y;
        pose[2] = where.pose.orientation.z;
        pose[3] = where.pose.orientation.w;
        pose[4] = where.pose.position.x;
        pose[5] = where.pose.position.y;
        pose[6] = where.pose.position.z;
    }
    return 1;
}

int xrb_acquire(uint32_t *index) {
    XrSwapchainImageAcquireInfo acquire = {XR_TYPE_SWAPCHAIN_IMAGE_ACQUIRE_INFO};
    CHECK(p_xrAcquireSwapchainImage(chain, &acquire, index));
    XrSwapchainImageWaitInfo wait = {XR_TYPE_SWAPCHAIN_IMAGE_WAIT_INFO};
    wait.timeout = XR_INFINITE_DURATION;
    XrResult r = p_xrWaitSwapchainImage(chain, &wait);
    if (r != XR_SUCCESS) {
        snprintf(message, sizeof message, "xrWaitSwapchainImage ended with %d", (int)r);
        XrSwapchainImageReleaseInfo release = {XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO};
        p_xrReleaseSwapchainImage(chain, &release);
        return 0;
    }
    return 1;
}

int xrb_release(void) {
    XrSwapchainImageReleaseInfo release = {XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO};
    CHECK(p_xrReleaseSwapchainImage(chain, &release));
    return 1;
}

/* Ends the frame begun by `xrb_wait`. With `show`, one quad layer of the
 * whole `width`×`height` swapchain image: `in_view` puts it in the VIEW
 * space (locked to the head), else in LOCAL. `pose` as in `xrb_wait`;
 * `pose_right`, when not NULL, places the right eye's quad (stereo) on its
 * own; `size` its width and height in metres. */
int xrb_end(int64_t display_time, int show, int in_view, const float pose[7], const float *pose_right, const float size[2],
            uint32_t width, uint32_t height, int stereo) {
    if (!frame_begun) return 0;
    frame_begun = 0;
    XrCompositionLayerQuad quad = {XR_TYPE_COMPOSITION_LAYER_QUAD};
    quad.layerFlags = 0;
    quad.space = in_view ? view_space : local_space;
    quad.eyeVisibility = XR_EYE_VISIBILITY_BOTH;
    quad.subImage.swapchain = chain;
    quad.subImage.imageRect.offset.x = 0;
    quad.subImage.imageRect.offset.y = 0;
    quad.subImage.imageRect.extent.width = (int32_t)width;
    quad.subImage.imageRect.extent.height = (int32_t)height;
    quad.subImage.imageArrayIndex = 0;
    quad.pose.orientation.x = pose[0];
    quad.pose.orientation.y = pose[1];
    quad.pose.orientation.z = pose[2];
    quad.pose.orientation.w = pose[3];
    quad.pose.position.x = pose[4];
    quad.pose.position.y = pose[5];
    quad.pose.position.z = pose[6];
    quad.size.width = size[0];
    quad.size.height = size[1];
    /* Two eyes: the image's left half to the left eye, its right half to
     * the right, the same quad. */
    XrCompositionLayerQuad right = quad;
    if (stereo) {
        quad.eyeVisibility = XR_EYE_VISIBILITY_LEFT;
        quad.subImage.imageRect.extent.width = (int32_t)(width / 2);
        right.eyeVisibility = XR_EYE_VISIBILITY_RIGHT;
        right.subImage.imageRect.offset.x = (int32_t)(width / 2);
        right.subImage.imageRect.extent.width = (int32_t)(width / 2);
        if (pose_right) {
            right.pose.orientation.x = pose_right[0];
            right.pose.orientation.y = pose_right[1];
            right.pose.orientation.z = pose_right[2];
            right.pose.orientation.w = pose_right[3];
            right.pose.position.x = pose_right[4];
            right.pose.position.y = pose_right[5];
            right.pose.position.z = pose_right[6];
        }
    }
    const XrCompositionLayerBaseHeader *layers[2] = {(const XrCompositionLayerBaseHeader *)&quad,
                                                     (const XrCompositionLayerBaseHeader *)&right};
    XrFrameEndInfo end = {XR_TYPE_FRAME_END_INFO};
    end.displayTime = display_time;
    end.environmentBlendMode = XR_ENVIRONMENT_BLEND_MODE_OPAQUE;
    end.layerCount = (show && chain != XR_NULL_HANDLE) ? (stereo ? 2 : 1) : 0;
    end.layers = end.layerCount ? layers : NULL;
    CHECK(p_xrEndFrame(session, &end));
    return 1;
}

/* Asks the runtime to end the session (it then goes STOPPING, EXITING). */
void xrb_request_exit(void) {
    if (session != XR_NULL_HANDLE && running) p_xrRequestExitSession(session);
}

/* Everything gone; `xrb_instance` starts again. */
void xrb_close(void) {
    xrb_drop_swapchain();
    if (view_space != XR_NULL_HANDLE) p_xrDestroySpace(view_space);
    if (local_space != XR_NULL_HANDLE) p_xrDestroySpace(local_space);
    view_space = local_space = XR_NULL_HANDLE;
    if (session != XR_NULL_HANDLE) {
        if (running) p_xrEndSession(session);
        p_xrDestroySession(session);
    }
    session = XR_NULL_HANDLE;
    if (instance != XR_NULL_HANDLE) p_xrDestroyInstance(instance);
    instance = XR_NULL_HANDLE;
    system_id = XR_NULL_SYSTEM_ID;
    running = quitting = frame_begun = 0;
}

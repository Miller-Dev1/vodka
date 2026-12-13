/* LOCAL VR EXPERIMENT: checks xrbridge.c against the real OpenXR runtime
 * without the game. Makes a D3D12 device, a session, an sRGB swapchain fed
 * by a copy from a UNORM texture (as the runner does), and shows a quad for
 * a few seconds: left half orange, right half blue.
 *
 *   cl /nologo /O2 bridge_check.c xrbridge.c d3d12.lib dxgi.lib
 *   bridge_check.exe [seconds]
 */
#define WIN32_LEAN_AND_MEAN
#define COBJMACROS
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>

const char *xrb_error(void);
int xrb_instance(uint32_t *luid_low, int32_t *luid_high, int32_t *min_level, char *runtime, int runtime_len);
int xrb_system_name(char *out, int len);
int xrb_session(void *device, void *queue);
int xrb_formats(int64_t *out, int cap);
int xrb_swapchain(int64_t format, uint32_t width, uint32_t height, void **images, int cap);
int xrb_poll(int *is_running, int *space_changed);
int xrb_wait(int64_t *display_time, int *should_render, float pose[7], int *pose_valid);
int xrb_acquire(uint32_t *index);
int xrb_release(void);
int xrb_end(int64_t display_time, int show, int in_view, const float pose[7], const float *pose_right, const float size[2], uint32_t width, uint32_t height, int stereo);
void xrb_request_exit(void);
void xrb_close(void);

#define W 640
#define H 360
#define FAIL(...) do { printf("FAIL: " __VA_ARGS__); printf("\n"); return 1; } while (0)

static D3D12_RESOURCE_BARRIER transition(ID3D12Resource *r, D3D12_RESOURCE_STATES a, D3D12_RESOURCE_STATES b) {
    D3D12_RESOURCE_BARRIER x = {0};
    x.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    x.Transition.pResource = r;
    x.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
    x.Transition.StateBefore = a;
    x.Transition.StateAfter = b;
    return x;
}

int main(int argc, char **argv) {
    double seconds = argc > 1 ? atof(argv[1]) : 6.0;
    uint32_t low; int32_t high, level; char runtime[160] = "", name[160] = "";
    if (!xrb_instance(&low, &high, &level, runtime, sizeof runtime)) FAIL("instance: %s", xrb_error());
    xrb_system_name(name, sizeof name);
    printf("runtime %s, headset %s, adapter %x:%x, level %x\n", runtime, name, high, low, level);

    IDXGIFactory4 *factory; IDXGIAdapter1 *adapter = NULL;
    if (FAILED(CreateDXGIFactory1(&IID_IDXGIFactory4, (void **)&factory))) FAIL("dxgi");
    LUID luid = {low, high};
    if (FAILED(IDXGIFactory4_EnumAdapterByLuid(factory, luid, &IID_IDXGIAdapter1, (void **)&adapter))) FAIL("adapter");
    ID3D12Device *device;
    if (FAILED(D3D12CreateDevice((IUnknown *)adapter, D3D_FEATURE_LEVEL_11_0, &IID_ID3D12Device, (void **)&device))) FAIL("device");
    D3D12_COMMAND_QUEUE_DESC qd = {D3D12_COMMAND_LIST_TYPE_DIRECT};
    ID3D12CommandQueue *queue;
    ID3D12Device_CreateCommandQueue(device, &qd, &IID_ID3D12CommandQueue, (void **)&queue);
    if (!xrb_session(device, queue)) FAIL("session: %s", xrb_error());

    int64_t formats[64]; int n = xrb_formats(formats, 64);
    printf("%d swapchain formats:", n);
    int srgb = 0;
    for (int i = 0; i < n; i++) { printf(" %lld", formats[i]); if (formats[i] == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB) srgb = 1; }
    printf("\n");
    if (!srgb) FAIL("no R8G8B8A8_UNORM_SRGB");
    void *images[8]; int count = xrb_swapchain(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, W, H, images, 8);
    if (count <= 0) FAIL("swapchain: %s", xrb_error());
    printf("swapchain with %d images\n", count);

    /* The source picture: a UNORM texture cleared in two halves. */
    D3D12_HEAP_PROPERTIES heap = {D3D12_HEAP_TYPE_DEFAULT};
    D3D12_RESOURCE_DESC desc = {D3D12_RESOURCE_DIMENSION_TEXTURE2D, 0, W, H, 1, 1, DXGI_FORMAT_R8G8B8A8_UNORM, {1, 0},
                                D3D12_TEXTURE_LAYOUT_UNKNOWN, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET};
    ID3D12Resource *source;
    if (FAILED(ID3D12Device_CreateCommittedResource(device, &heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, NULL,
                                                    &IID_ID3D12Resource, (void **)&source))) FAIL("source");
    D3D12_DESCRIPTOR_HEAP_DESC hd = {D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1};
    ID3D12DescriptorHeap *rtvs;
    ID3D12Device_CreateDescriptorHeap(device, &hd, &IID_ID3D12DescriptorHeap, (void **)&rtvs);
    D3D12_CPU_DESCRIPTOR_HANDLE rtv;
    ID3D12DescriptorHeap_GetCPUDescriptorHandleForHeapStart(rtvs, &rtv);
    ID3D12Device_CreateRenderTargetView(device, source, NULL, rtv);
    ID3D12CommandAllocator *alloc; ID3D12GraphicsCommandList *list; ID3D12Fence *fence; UINT64 fenced = 0;
    ID3D12Device_CreateCommandAllocator(device, D3D12_COMMAND_LIST_TYPE_DIRECT, &IID_ID3D12CommandAllocator, (void **)&alloc);
    ID3D12Device_CreateCommandList(device, 0, D3D12_COMMAND_LIST_TYPE_DIRECT, alloc, NULL, &IID_ID3D12GraphicsCommandList, (void **)&list);
    ID3D12Device_CreateFence(device, 0, D3D12_FENCE_FLAG_NONE, &IID_ID3D12Fence, (void **)&fence);
    {
        D3D12_RESOURCE_BARRIER b = transition(source, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_RENDER_TARGET);
        ID3D12GraphicsCommandList_ResourceBarrier(list, 1, &b);
        float orange[4] = {1.0f, 0.5f, 0.1f, 1.0f}, blue[4] = {0.1f, 0.3f, 1.0f, 1.0f};
        D3D12_RECT left = {0, 0, W / 2, H}, right = {W / 2, 0, W, H};
        ID3D12GraphicsCommandList_ClearRenderTargetView(list, rtv, orange, 1, &left);
        ID3D12GraphicsCommandList_ClearRenderTargetView(list, rtv, blue, 1, &right);
        b = transition(source, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COMMON);
        ID3D12GraphicsCommandList_ResourceBarrier(list, 1, &b);
        ID3D12GraphicsCommandList_Close(list);
        ID3D12CommandQueue_ExecuteCommandLists(queue, 1, (ID3D12CommandList **)&list);
        ID3D12CommandQueue_Signal(queue, fence, ++fenced);
    }

    ULONGLONG start = GetTickCount64(), began = 0;
    int shown = 0, skipped = 0, valid_poses = 0, running = 0, changed = 0;
    while (GetTickCount64() - start < (ULONGLONG)(seconds * 1000 + 15000)) {
        if (!xrb_poll(&running, &changed)) FAIL("poll: %s", xrb_error());
        if (!running) { Sleep(20); continue; }
        if (!began) began = GetTickCount64();
        if (GetTickCount64() - began > seconds * 1000) break;
        int64_t t; int render, valid; float pose[7];
        if (!xrb_wait(&t, &render, pose, &valid)) FAIL("wait: %s", xrb_error());
        valid_poses += valid;
        int show = 0;
        if (render) {
            uint32_t index;
            if (!xrb_acquire(&index)) FAIL("acquire: %s", xrb_error());
            if (ID3D12Fence_GetCompletedValue(fence) < fenced) ID3D12Fence_SetEventOnCompletion(fence, fenced, NULL);
            ID3D12CommandAllocator_Reset(alloc);
            ID3D12GraphicsCommandList_Reset(list, alloc, NULL);
            ID3D12Resource *image = (ID3D12Resource *)images[index];
            D3D12_RESOURCE_BARRIER b[2] = {transition(image, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST),
                                           transition(source, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE)};
            ID3D12GraphicsCommandList_ResourceBarrier(list, 2, b);
            ID3D12GraphicsCommandList_CopyResource(list, image, source);
            b[0] = transition(image, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET);
            b[1] = transition(source, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON);
            ID3D12GraphicsCommandList_ResourceBarrier(list, 2, b);
            ID3D12GraphicsCommandList_Close(list);
            ID3D12CommandQueue_ExecuteCommandLists(queue, 1, (ID3D12CommandList **)&list);
            ID3D12CommandQueue_Signal(queue, fence, ++fenced);
            if (!xrb_release()) FAIL("release: %s", xrb_error());
            show = 1;
        }
        float at[7] = {0, 0, 0, 1, 0, 0, -1.5f}, size[2] = {1.6f, 0.9f};
        if (!xrb_end(t, show, 1, at, NULL, size, W, H, 0)) FAIL("end: %s", xrb_error());
        if (show) shown++; else skipped++;
    }
    if (!began) FAIL("the session never started running (is the headset awake?)");
    printf("frames shown %d, skipped %d, tracked poses %d\n", shown, skipped, valid_poses);
    if (ID3D12Fence_GetCompletedValue(fence) < fenced) ID3D12Fence_SetEventOnCompletion(fence, fenced, NULL);
    ID3D12Device_GetDeviceRemovedReason(device) == S_OK ? printf("device fine\n") : printf("device removed!\n");
    xrb_request_exit();
    for (int i = 0; i < 50; i++) { xrb_poll(&running, &changed); Sleep(10); }
    xrb_close();
    printf(shown > 0 ? "PASS\n" : "FAIL: nothing shown\n");
    return shown > 0 ? 0 : 1;
}

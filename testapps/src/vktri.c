/* vktri.exe: animated triangle through Vulkan. vulkan-1.dll is loaded with
 * LoadLibrary at runtime (no import), so a missing loader is a FAIL reason.
 * Under Wine this goes winevulkan -> MoltenVK or KosmicKrisp; the driver name
 * is printed when VkPhysicalDeviceDriverProperties is available.
 *   --gpu N   use physical device index N instead of the best-scoring one
 * Frames 0 and N-1 copy the centre and corner pixels of the swapchain image
 * (created with TRANSFER_SRC usage) into a host-visible buffer after the render
 * pass, wait for the frame's fence, and check them (common.h "Back-buffer
 * readback").
 */
#define VK_USE_PLATFORM_WIN32_KHR
#define VK_NO_PROTOTYPES
#include "common.h"
#include <vulkan/vulkan.h>
#include <math.h>
#include <string.h>
#include <stdlib.h>
#include "gen/tri_vert_spv.h"
#include "gen/tri_frag_spv.h"

#define MAX_FRAMES 2
#define MAX_IMAGES 8

#define VK_GLOBAL_FUNCS(X) \
    X(vkCreateInstance) X(vkEnumerateInstanceExtensionProperties)
#define VK_INSTANCE_FUNCS(X) \
    X(vkDestroyInstance) X(vkEnumeratePhysicalDevices) X(vkGetPhysicalDeviceProperties) \
    X(vkGetPhysicalDeviceQueueFamilyProperties) X(vkGetPhysicalDeviceMemoryProperties) \
    X(vkEnumerateDeviceExtensionProperties) X(vkCreateDevice) X(vkGetDeviceProcAddr) \
    X(vkCreateWin32SurfaceKHR) X(vkDestroySurfaceKHR) X(vkGetPhysicalDeviceSurfaceSupportKHR) \
    X(vkGetPhysicalDeviceSurfaceCapabilitiesKHR) X(vkGetPhysicalDeviceSurfaceFormatsKHR) \
    X(vkGetPhysicalDeviceSurfacePresentModesKHR)
#define VK_DEVICE_FUNCS(X) \
    X(vkDestroyDevice) X(vkGetDeviceQueue) X(vkCreateSwapchainKHR) X(vkDestroySwapchainKHR) \
    X(vkGetSwapchainImagesKHR) X(vkAcquireNextImageKHR) X(vkQueuePresentKHR) X(vkCreateImageView) \
    X(vkDestroyImageView) X(vkCreateRenderPass) X(vkDestroyRenderPass) X(vkCreateFramebuffer) \
    X(vkDestroyFramebuffer) X(vkCreateShaderModule) X(vkDestroyShaderModule) X(vkCreatePipelineLayout) \
    X(vkDestroyPipelineLayout) X(vkCreateGraphicsPipelines) X(vkDestroyPipeline) X(vkCreateBuffer) \
    X(vkDestroyBuffer) X(vkGetBufferMemoryRequirements) X(vkAllocateMemory) X(vkFreeMemory) \
    X(vkBindBufferMemory) X(vkMapMemory) X(vkUnmapMemory) X(vkCreateCommandPool) X(vkDestroyCommandPool) \
    X(vkAllocateCommandBuffers) X(vkBeginCommandBuffer) X(vkEndCommandBuffer) X(vkResetCommandBuffer) \
    X(vkCmdBeginRenderPass) X(vkCmdEndRenderPass) X(vkCmdBindPipeline) X(vkCmdSetViewport) \
    X(vkCmdSetScissor) X(vkCmdBindVertexBuffers) X(vkCmdPushConstants) X(vkCmdDraw) \
    X(vkCreateSemaphore) X(vkDestroySemaphore) X(vkCreateFence) X(vkDestroyFence) X(vkWaitForFences) \
    X(vkResetFences) X(vkQueueSubmit) X(vkDeviceWaitIdle) X(vkCmdPipelineBarrier) \
    X(vkCmdCopyImageToBuffer)

#define DECLARE(n) static PFN_##n n;
static PFN_vkGetInstanceProcAddr vkGetInstanceProcAddr_;
VK_GLOBAL_FUNCS(DECLARE)
VK_INSTANCE_FUNCS(DECLARE)
VK_DEVICE_FUNCS(DECLARE)

static int g_gpu = -1;
static HWND g_hwnd;
static VkInstance inst;
static VkSurfaceKHR surf;
static VkPhysicalDevice pdev;
static VkDevice dev;
static VkQueue queue;
static uint32_t qfam;
static VkSurfaceFormatKHR sfmt;
static VkPresentModeKHR pmode;
static VkRenderPass rpass;
static VkSwapchainKHR swapchain;
static VkExtent2D extent;
static uint32_t nimages;
static VkImage images[MAX_IMAGES];
static VkImageView views[MAX_IMAGES];
static VkFramebuffer fbs[MAX_IMAGES];
static VkSemaphore render_done[MAX_IMAGES];
static int g_rb_usage;            /* swapchain images can be TRANSFER_SRC */
static VkBuffer rb_buf;           /* 2 pixels: centre at 0, corner at 4 */
static VkDeviceMemory rb_mem;
static const unsigned char *rb_map;

static const char *vkres(VkResult r)
{
    switch (r) {
    case VK_SUCCESS: return "VK_SUCCESS";
    case VK_NOT_READY: return "VK_NOT_READY";
    case VK_TIMEOUT: return "VK_TIMEOUT";
    case VK_SUBOPTIMAL_KHR: return "VK_SUBOPTIMAL_KHR";
    case VK_ERROR_OUT_OF_HOST_MEMORY: return "VK_ERROR_OUT_OF_HOST_MEMORY";
    case VK_ERROR_OUT_OF_DEVICE_MEMORY: return "VK_ERROR_OUT_OF_DEVICE_MEMORY";
    case VK_ERROR_INITIALIZATION_FAILED: return "VK_ERROR_INITIALIZATION_FAILED";
    case VK_ERROR_DEVICE_LOST: return "VK_ERROR_DEVICE_LOST";
    case VK_ERROR_LAYER_NOT_PRESENT: return "VK_ERROR_LAYER_NOT_PRESENT";
    case VK_ERROR_EXTENSION_NOT_PRESENT: return "VK_ERROR_EXTENSION_NOT_PRESENT";
    case VK_ERROR_FEATURE_NOT_PRESENT: return "VK_ERROR_FEATURE_NOT_PRESENT";
    case VK_ERROR_INCOMPATIBLE_DRIVER: return "VK_ERROR_INCOMPATIBLE_DRIVER";
    case VK_ERROR_SURFACE_LOST_KHR: return "VK_ERROR_SURFACE_LOST_KHR";
    case VK_ERROR_NATIVE_WINDOW_IN_USE_KHR: return "VK_ERROR_NATIVE_WINDOW_IN_USE_KHR";
    case VK_ERROR_OUT_OF_DATE_KHR: return "VK_ERROR_OUT_OF_DATE_KHR";
    default: return "VK_ERROR_other";
    }
}

#define VKCHECK(expr, what) do { VkResult r_ = (expr); \
    if (r_ != VK_SUCCESS) tri_fail("%s failed: %s (%d)", what, vkres(r_), (int)r_); } while (0)

static int extra_args(int argc, char **argv, int *i)
{
    const char *v;
    if ((v = tri_arg_value(argc, argv, i, "--gpu"))) return tri_parse_int(v, &g_gpu) && g_gpu >= 0;
    return 0;
}

static int has_ext(const VkExtensionProperties *e, uint32_t n, const char *name)
{
    uint32_t i;
    for (i = 0; i < n; i++)
        if (!strcmp(e[i].extensionName, name)) return 1;
    return 0;
}

static const char *devtype(VkPhysicalDeviceType t)
{
    switch (t) {
    case VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU: return "integrated";
    case VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU: return "discrete";
    case VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU: return "virtual";
    case VK_PHYSICAL_DEVICE_TYPE_CPU: return "cpu";
    default: return "other";
    }
}

static void destroy_swapchain_resources(void)
{
    uint32_t i;
    for (i = 0; i < nimages; i++) {
        if (fbs[i]) vkDestroyFramebuffer(dev, fbs[i], NULL);
        if (views[i]) vkDestroyImageView(dev, views[i], NULL);
        if (render_done[i]) vkDestroySemaphore(dev, render_done[i], NULL);
        fbs[i] = VK_NULL_HANDLE;
        views[i] = VK_NULL_HANDLE;
        render_done[i] = VK_NULL_HANDLE;
    }
    nimages = 0;
}

/* Returns 0 when the surface has zero size (minimized). */
static int create_swapchain(void)
{
    VkSurfaceCapabilitiesKHR caps;
    VkSwapchainCreateInfoKHR ci;
    VkSwapchainKHR old = swapchain;
    uint32_t i, n;
    VkCompositeAlphaFlagBitsKHR alpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;

    VKCHECK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(pdev, surf, &caps), "vkGetPhysicalDeviceSurfaceCapabilitiesKHR");
    extent = caps.currentExtent;
    if (extent.width == 0xFFFFFFFFu) {
        int w, h;
        tri_client_size(g_hwnd, &w, &h);
        extent.width = (uint32_t)w;
        extent.height = (uint32_t)h;
        if (extent.width < caps.minImageExtent.width) extent.width = caps.minImageExtent.width;
        if (extent.height < caps.minImageExtent.height) extent.height = caps.minImageExtent.height;
        if (extent.width > caps.maxImageExtent.width) extent.width = caps.maxImageExtent.width;
        if (extent.height > caps.maxImageExtent.height) extent.height = caps.maxImageExtent.height;
    }
    if (extent.width == 0 || extent.height == 0) return 0;

    n = caps.minImageCount + 1;
    if (caps.maxImageCount && n > caps.maxImageCount) n = caps.maxImageCount;
    if (n > MAX_IMAGES) n = MAX_IMAGES;
    if (!(caps.supportedCompositeAlpha & VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR)) {
        static const VkCompositeAlphaFlagBitsKHR order[] = {
            VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR, VK_COMPOSITE_ALPHA_PRE_MULTIPLIED_BIT_KHR,
            VK_COMPOSITE_ALPHA_POST_MULTIPLIED_BIT_KHR,
        };
        for (i = 0; i < 3; i++)
            if (caps.supportedCompositeAlpha & order[i]) { alpha = order[i]; break; }
    }

    memset(&ci, 0, sizeof ci);
    ci.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR;
    ci.surface = surf;
    ci.minImageCount = n;
    ci.imageFormat = sfmt.format;
    ci.imageColorSpace = sfmt.colorSpace;
    ci.imageExtent = extent;
    ci.imageArrayLayers = 1;
    ci.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    g_rb_usage = (caps.supportedUsageFlags & VK_IMAGE_USAGE_TRANSFER_SRC_BIT) != 0;
    if (g_rb_usage) ci.imageUsage |= VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    ci.imageSharingMode = VK_SHARING_MODE_EXCLUSIVE;
    ci.preTransform = caps.currentTransform;
    ci.compositeAlpha = alpha;
    ci.presentMode = pmode;
    ci.clipped = VK_TRUE;
    ci.oldSwapchain = old;
    VKCHECK(vkCreateSwapchainKHR(dev, &ci, NULL, &swapchain), "vkCreateSwapchainKHR");
    if (old) vkDestroySwapchainKHR(dev, old, NULL);

    n = MAX_IMAGES;
    VKCHECK(vkGetSwapchainImagesKHR(dev, swapchain, &n, images), "vkGetSwapchainImagesKHR");
    nimages = n;
    for (i = 0; i < nimages; i++) {
        VkImageViewCreateInfo vi;
        VkFramebufferCreateInfo fi;
        VkSemaphoreCreateInfo si;
        memset(&vi, 0, sizeof vi);
        vi.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        vi.image = images[i];
        vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
        vi.format = sfmt.format;
        vi.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
        vi.subresourceRange.levelCount = 1;
        vi.subresourceRange.layerCount = 1;
        VKCHECK(vkCreateImageView(dev, &vi, NULL, &views[i]), "vkCreateImageView");
        memset(&fi, 0, sizeof fi);
        fi.sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO;
        fi.renderPass = rpass;
        fi.attachmentCount = 1;
        fi.pAttachments = &views[i];
        fi.width = extent.width;
        fi.height = extent.height;
        fi.layers = 1;
        VKCHECK(vkCreateFramebuffer(dev, &fi, NULL, &fbs[i]), "vkCreateFramebuffer");
        memset(&si, 0, sizeof si);
        si.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;
        VKCHECK(vkCreateSemaphore(dev, &si, NULL, &render_done[i]), "vkCreateSemaphore");
    }
    return 1;
}

static int recreate_swapchain(void)
{
    vkDeviceWaitIdle(dev);
    destroy_swapchain_resources();
    return create_swapchain();
}

static VkShaderModule make_module(const uint32_t *code, size_t size)
{
    VkShaderModuleCreateInfo ci;
    VkShaderModule m;
    memset(&ci, 0, sizeof ci);
    ci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    ci.codeSize = size;
    ci.pCode = code;
    VKCHECK(vkCreateShaderModule(dev, &ci, NULL, &m), "vkCreateShaderModule");
    return m;
}

static void image_barrier(VkCommandBuffer cb, VkImage img, VkImageLayout from, VkImageLayout to,
                          VkAccessFlags src_access, VkAccessFlags dst_access,
                          VkPipelineStageFlags src_stage, VkPipelineStageFlags dst_stage)
{
    VkImageMemoryBarrier b;
    memset(&b, 0, sizeof b);
    b.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
    b.srcAccessMask = src_access;
    b.dstAccessMask = dst_access;
    b.oldLayout = from;
    b.newLayout = to;
    b.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = img;
    b.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    b.subresourceRange.levelCount = 1;
    b.subresourceRange.layerCount = 1;
    vkCmdPipelineBarrier(cb, src_stage, dst_stage, 0, 0, NULL, 0, NULL, 1, &b);
}

/* Records the copy of the centre and corner pixels of `img` (left in
 * PRESENT_SRC by the render pass) into rb_buf, and restores PRESENT_SRC. */
static void record_readback(VkCommandBuffer cb, VkImage img)
{
    VkBufferImageCopy r[2];
    VkMemoryBarrier host;
    int i;
    image_barrier(cb, img, VK_IMAGE_LAYOUT_PRESENT_SRC_KHR, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                  VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, VK_ACCESS_TRANSFER_READ_BIT,
                  VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT);
    memset(r, 0, sizeof r);
    for (i = 0; i < 2; i++) {
        r[i].bufferOffset = (VkDeviceSize)(4 * i);
        r[i].imageSubresource.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
        r[i].imageSubresource.layerCount = 1;
        r[i].imageOffset.x = i == 0 ? (int32_t)(extent.width / 2) : 2;
        r[i].imageOffset.y = i == 0 ? (int32_t)(extent.height / 2) : 2;
        r[i].imageExtent.width = 1;
        r[i].imageExtent.height = 1;
        r[i].imageExtent.depth = 1;
    }
    vkCmdCopyImageToBuffer(cb, img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, rb_buf, 2, r);
    image_barrier(cb, img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
                  VK_ACCESS_TRANSFER_READ_BIT, 0,
                  VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT);
    memset(&host, 0, sizeof host);
    host.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER;
    host.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    host.dstAccessMask = VK_ACCESS_HOST_READ_BIT;
    vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 1, &host, 0, NULL, 0, NULL);
}

/* One pixel of rb_map as 0xRRGGBB in linear 8-bit, per the surface format. */
static unsigned rb_pixel(int i)
{
    const unsigned char *p = rb_map + 4 * i;
    unsigned rgb;
    switch ((int)sfmt.format) {
    case VK_FORMAT_B8G8R8A8_UNORM:
    case VK_FORMAT_B8G8R8A8_SRGB:
        rgb = ((unsigned)p[2] << 16) | ((unsigned)p[1] << 8) | p[0];
        break;
    case VK_FORMAT_R8G8B8A8_UNORM:
    case VK_FORMAT_R8G8B8A8_SRGB:
        rgb = ((unsigned)p[0] << 16) | ((unsigned)p[1] << 8) | p[2];
        break;
    default:
        tri_fail("readback: surface format %d is not an 8-bit RGBA/BGRA format (rerun with --no-readback)",
                 (int)sfmt.format);
    }
    if (sfmt.format == VK_FORMAT_B8G8R8A8_SRGB || sfmt.format == VK_FORMAT_R8G8B8A8_SRGB)
        rgb = tri_srgb_to_linear_rgb(rgb);
    return rgb;
}

int main(int argc, char **argv)
{
    tri_opts o;
    HMODULE lib;
    PFN_vkEnumerateInstanceVersion enum_ver;
    uint32_t loader_ver = VK_API_VERSION_1_0, inst_api, n, i, best_score = 0;
    VkExtensionProperties *exts;
    const char *inst_exts[8];
    uint32_t ninst_exts = 0;
    VkInstanceCreateFlags inst_flags = 0;
    VkApplicationInfo app;
    VkInstanceCreateInfo ici;
    VkWin32SurfaceCreateInfoKHR wci;
    VkPhysicalDevice *pdevs;
    VkPhysicalDeviceProperties props;
    const char *dev_exts[4];
    uint32_t ndev_exts = 0;
    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci;
    VkDeviceCreateInfo dci;
    VkSurfaceFormatKHR fmts[64];
    VkPresentModeKHR pmodes[16];
    VkAttachmentDescription att;
    VkAttachmentReference aref;
    VkSubpassDescription sub;
    VkSubpassDependency dep;
    VkRenderPassCreateInfo rpci;
    VkShaderModule vsm, fsm;
    VkPushConstantRange pcr;
    VkPipelineLayoutCreateInfo plci;
    VkPipelineLayout layout;
    VkPipeline pipe;
    VkBuffer vbuf;
    VkDeviceMemory vmem;
    VkMemoryRequirements mreq;
    VkPhysicalDeviceMemoryProperties mprops;
    VkCommandPool pool;
    VkCommandBuffer cmds[MAX_FRAMES];
    VkSemaphore img_avail[MAX_FRAMES];
    VkFence inflight[MAX_FRAMES];
    char adapter[VK_MAX_PHYSICAL_DEVICE_NAME_SIZE + 1];
    int frame, f = 0, need_recreate = 0, recreates = 0;

    tri_init(&o, "vulkan", argc, argv, extra_args, "[--gpu N]");
    o.fs_change_display_mode = 1;

    lib = LoadLibraryA("vulkan-1.dll");
    if (!lib) tri_fail("vulkan-1.dll not found (err %lu)", GetLastError());
    vkGetInstanceProcAddr_ = (PFN_vkGetInstanceProcAddr)(void *)GetProcAddress(lib, "vkGetInstanceProcAddr");
    if (!vkGetInstanceProcAddr_) tri_fail("vkGetInstanceProcAddr not exported by vulkan-1.dll");
#define LOAD_GLOBAL(fn) if (!(fn = (PFN_##fn)vkGetInstanceProcAddr_(NULL, #fn))) tri_fail("missing " #fn);
    VK_GLOBAL_FUNCS(LOAD_GLOBAL)
    enum_ver = (PFN_vkEnumerateInstanceVersion)vkGetInstanceProcAddr_(NULL, "vkEnumerateInstanceVersion");
    if (enum_ver) enum_ver(&loader_ver);
    tri_kv("vk_loader_version", "%u.%u.%u", VK_API_VERSION_MAJOR(loader_ver), VK_API_VERSION_MINOR(loader_ver), VK_API_VERSION_PATCH(loader_ver));
    inst_api = loader_ver >= VK_API_VERSION_1_3 ? VK_API_VERSION_1_3 : loader_ver >= VK_API_VERSION_1_1 ? loader_ver : VK_API_VERSION_1_0;
    inst_api = VK_MAKE_API_VERSION(0, VK_API_VERSION_MAJOR(inst_api), VK_API_VERSION_MINOR(inst_api), 0);

    VKCHECK(vkEnumerateInstanceExtensionProperties(NULL, &n, NULL), "vkEnumerateInstanceExtensionProperties");
    exts = (VkExtensionProperties *)calloc(n ? n : 1, sizeof *exts);
    VKCHECK(vkEnumerateInstanceExtensionProperties(NULL, &n, exts), "vkEnumerateInstanceExtensionProperties");
    if (!has_ext(exts, n, VK_KHR_SURFACE_EXTENSION_NAME)) tri_fail("instance lacks " VK_KHR_SURFACE_EXTENSION_NAME);
    if (!has_ext(exts, n, VK_KHR_WIN32_SURFACE_EXTENSION_NAME)) tri_fail("instance lacks " VK_KHR_WIN32_SURFACE_EXTENSION_NAME);
    inst_exts[ninst_exts++] = VK_KHR_SURFACE_EXTENSION_NAME;
    inst_exts[ninst_exts++] = VK_KHR_WIN32_SURFACE_EXTENSION_NAME;
    if (has_ext(exts, n, "VK_KHR_portability_enumeration")) {
        inst_exts[ninst_exts++] = "VK_KHR_portability_enumeration";
        inst_flags |= 0x00000001; /* VK_INSTANCE_CREATE_ENUMERATE_PORTABILITY_BIT_KHR */
    }
    if (inst_api == VK_API_VERSION_1_0 && has_ext(exts, n, VK_KHR_GET_PHYSICAL_DEVICE_PROPERTIES_2_EXTENSION_NAME))
        inst_exts[ninst_exts++] = VK_KHR_GET_PHYSICAL_DEVICE_PROPERTIES_2_EXTENSION_NAME;
    free(exts);

    memset(&app, 0, sizeof app);
    app.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    app.pApplicationName = "wintomac vktri";
    app.pEngineName = "wintomac-testapps";
    app.apiVersion = inst_api;
    memset(&ici, 0, sizeof ici);
    ici.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    ici.flags = inst_flags;
    ici.pApplicationInfo = &app;
    ici.enabledExtensionCount = ninst_exts;
    ici.ppEnabledExtensionNames = inst_exts;
    VKCHECK(vkCreateInstance(&ici, NULL, &inst), "vkCreateInstance");
#define LOAD_INSTANCE(fn) if (!(fn = (PFN_##fn)vkGetInstanceProcAddr_(inst, #fn))) tri_fail("missing " #fn);
    VK_INSTANCE_FUNCS(LOAD_INSTANCE)

    g_hwnd = tri_create_window(&o, "wintomac vktri");
    memset(&wci, 0, sizeof wci);
    wci.sType = VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR;
    wci.hinstance = GetModuleHandleA(NULL);
    wci.hwnd = g_hwnd;
    VKCHECK(vkCreateWin32SurfaceKHR(inst, &wci, NULL, &surf), "vkCreateWin32SurfaceKHR");

    VKCHECK(vkEnumeratePhysicalDevices(inst, &n, NULL), "vkEnumeratePhysicalDevices");
    if (!n) tri_fail("no Vulkan physical devices");
    pdevs = (VkPhysicalDevice *)calloc(n, sizeof *pdevs);
    VKCHECK(vkEnumeratePhysicalDevices(inst, &n, pdevs), "vkEnumeratePhysicalDevices");
    for (i = 0; i < n; i++) {
        VkQueueFamilyProperties qf[32];
        uint32_t nq = 32, q, score = 0, fam = 0;
        vkGetPhysicalDeviceProperties(pdevs[i], &props);
        tri_kv("vk_device", "%u %s (%s)", i, props.deviceName, devtype(props.deviceType));
        vkGetPhysicalDeviceQueueFamilyProperties(pdevs[i], &nq, qf);
        for (q = 0; q < nq; q++) {
            VkBool32 present = VK_FALSE;
            vkGetPhysicalDeviceSurfaceSupportKHR(pdevs[i], q, surf, &present);
            if ((qf[q].queueFlags & VK_QUEUE_GRAPHICS_BIT) && present) { fam = q; score = 1; break; }
        }
        if (!score) continue;
        if (props.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU) score = 4;
        else if (props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU) score = 3;
        else if (props.deviceType != VK_PHYSICAL_DEVICE_TYPE_CPU) score = 2;
        if (g_gpu >= 0) score = ((uint32_t)g_gpu == i) ? 100 : 0;
        if (score > best_score) { best_score = score; pdev = pdevs[i]; qfam = fam; }
    }
    free(pdevs);
    if (!pdev) tri_fail("no physical device with a graphics+present queue%s", g_gpu >= 0 ? " at --gpu index" : "");

    vkGetPhysicalDeviceProperties(pdev, &props);
    snprintf(adapter, sizeof adapter, "%s", props.deviceName);
    tri_kv("vk_device_type", "%s", devtype(props.deviceType));
    tri_kv("vk_device_api", "%u.%u.%u", VK_API_VERSION_MAJOR(props.apiVersion), VK_API_VERSION_MINOR(props.apiVersion), VK_API_VERSION_PATCH(props.apiVersion));
    tri_kv("vk_driver_version_raw", "0x%08x", props.driverVersion);
    tri_kv("adapter_vendor_id", "0x%04x", props.vendorID);
    tri_kv("adapter_device_id", "0x%04x", props.deviceID);

    VKCHECK(vkEnumerateDeviceExtensionProperties(pdev, NULL, &n, NULL), "vkEnumerateDeviceExtensionProperties");
    exts = (VkExtensionProperties *)calloc(n ? n : 1, sizeof *exts);
    VKCHECK(vkEnumerateDeviceExtensionProperties(pdev, NULL, &n, exts), "vkEnumerateDeviceExtensionProperties");
    if (!has_ext(exts, n, VK_KHR_SWAPCHAIN_EXTENSION_NAME)) tri_fail("device lacks " VK_KHR_SWAPCHAIN_EXTENSION_NAME);
    dev_exts[ndev_exts++] = VK_KHR_SWAPCHAIN_EXTENSION_NAME;
    if (has_ext(exts, n, "VK_KHR_portability_subset")) {
        dev_exts[ndev_exts++] = "VK_KHR_portability_subset";
        tri_kv("vk_portability_subset", "1");
    }
    {
        int driver_props = inst_api >= VK_API_VERSION_1_1 &&
                           (props.apiVersion >= VK_API_VERSION_1_2 || has_ext(exts, n, VK_KHR_DRIVER_PROPERTIES_EXTENSION_NAME));
        PFN_vkGetPhysicalDeviceProperties2 gp2 = (PFN_vkGetPhysicalDeviceProperties2)vkGetInstanceProcAddr_(inst, "vkGetPhysicalDeviceProperties2");
        if (driver_props && gp2) {
            VkPhysicalDeviceDriverProperties dp;
            VkPhysicalDeviceProperties2 p2;
            memset(&dp, 0, sizeof dp);
            dp.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES;
            memset(&p2, 0, sizeof p2);
            p2.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2;
            p2.pNext = &dp;
            gp2(pdev, &p2);
            tri_kv("vk_driver_name", "%s", dp.driverName);
            tri_kv("vk_driver_info", "%s", dp.driverInfo);
            tri_kv("vk_driver_id", "%d", (int)dp.driverID);
        }
    }
    free(exts);

    memset(&qci, 0, sizeof qci);
    qci.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
    qci.queueFamilyIndex = qfam;
    qci.queueCount = 1;
    qci.pQueuePriorities = &prio;
    memset(&dci, 0, sizeof dci);
    dci.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
    dci.queueCreateInfoCount = 1;
    dci.pQueueCreateInfos = &qci;
    dci.enabledExtensionCount = ndev_exts;
    dci.ppEnabledExtensionNames = dev_exts;
    VKCHECK(vkCreateDevice(pdev, &dci, NULL, &dev), "vkCreateDevice");
#define LOAD_DEVICE(fn) if (!(fn = (PFN_##fn)vkGetDeviceProcAddr(dev, #fn))) tri_fail("missing " #fn);
    VK_DEVICE_FUNCS(LOAD_DEVICE)
    vkGetDeviceQueue(dev, qfam, 0, &queue);

    n = 64;
    VKCHECK(vkGetPhysicalDeviceSurfaceFormatsKHR(pdev, surf, &n, fmts), "vkGetPhysicalDeviceSurfaceFormatsKHR");
    if (!n) tri_fail("surface reports no formats");
    sfmt = fmts[0];
    for (i = 0; i < n; i++)
        if ((fmts[i].format == VK_FORMAT_B8G8R8A8_UNORM || fmts[i].format == VK_FORMAT_R8G8B8A8_UNORM) &&
            fmts[i].colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR) { sfmt = fmts[i]; break; }
    tri_kv("vk_surface_format", "%d", (int)sfmt.format);

    n = 16;
    VKCHECK(vkGetPhysicalDeviceSurfacePresentModesKHR(pdev, surf, &n, pmodes), "vkGetPhysicalDeviceSurfacePresentModesKHR");
    pmode = VK_PRESENT_MODE_FIFO_KHR;
    if (!o.vsync) {
        int have_imm = 0, have_mbox = 0;
        for (i = 0; i < n; i++) {
            if (pmodes[i] == VK_PRESENT_MODE_IMMEDIATE_KHR) have_imm = 1;
            if (pmodes[i] == VK_PRESENT_MODE_MAILBOX_KHR) have_mbox = 1;
        }
        if (have_imm) pmode = VK_PRESENT_MODE_IMMEDIATE_KHR;
        else if (have_mbox) pmode = VK_PRESENT_MODE_MAILBOX_KHR;
        else tri_kv("note", "no IMMEDIATE/MAILBOX present mode; using FIFO");
    }
    tri_kv("vk_present_mode", "%s", pmode == VK_PRESENT_MODE_FIFO_KHR ? "fifo" :
           pmode == VK_PRESENT_MODE_IMMEDIATE_KHR ? "immediate" : "mailbox");

    memset(&att, 0, sizeof att);
    att.format = sfmt.format;
    att.samples = VK_SAMPLE_COUNT_1_BIT;
    att.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
    att.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    att.stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;
    att.stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
    att.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    att.finalLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
    aref.attachment = 0;
    aref.layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    memset(&sub, 0, sizeof sub);
    sub.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS;
    sub.colorAttachmentCount = 1;
    sub.pColorAttachments = &aref;
    memset(&dep, 0, sizeof dep);
    dep.srcSubpass = VK_SUBPASS_EXTERNAL;
    dep.dstSubpass = 0;
    dep.srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    dep.dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    dep.dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    memset(&rpci, 0, sizeof rpci);
    rpci.sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO;
    rpci.attachmentCount = 1;
    rpci.pAttachments = &att;
    rpci.subpassCount = 1;
    rpci.pSubpasses = &sub;
    rpci.dependencyCount = 1;
    rpci.pDependencies = &dep;
    VKCHECK(vkCreateRenderPass(dev, &rpci, NULL, &rpass), "vkCreateRenderPass");

    if (!create_swapchain()) tri_fail("surface has zero size at startup");
    tri_kv("vk_swapchain_images", "%u", nimages);

    vsm = make_module(tri_vert_spv, sizeof tri_vert_spv);
    fsm = make_module(tri_frag_spv, sizeof tri_frag_spv);
    memset(&pcr, 0, sizeof pcr);
    pcr.stageFlags = VK_SHADER_STAGE_VERTEX_BIT;
    pcr.size = 16;
    memset(&plci, 0, sizeof plci);
    plci.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    plci.pushConstantRangeCount = 1;
    plci.pPushConstantRanges = &pcr;
    VKCHECK(vkCreatePipelineLayout(dev, &plci, NULL, &layout), "vkCreatePipelineLayout");
    {
        VkPipelineShaderStageCreateInfo stages[2];
        VkVertexInputBindingDescription bind;
        VkVertexInputAttributeDescription attrs[2];
        VkPipelineVertexInputStateCreateInfo vin;
        VkPipelineInputAssemblyStateCreateInfo ia;
        VkPipelineViewportStateCreateInfo vps;
        VkPipelineRasterizationStateCreateInfo rs;
        VkPipelineMultisampleStateCreateInfo ms;
        VkPipelineColorBlendAttachmentState cba;
        VkPipelineColorBlendStateCreateInfo cb;
        VkDynamicState dyn[2] = { VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR };
        VkPipelineDynamicStateCreateInfo ds;
        VkGraphicsPipelineCreateInfo gp;

        memset(stages, 0, sizeof stages);
        stages[0].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        stages[0].stage = VK_SHADER_STAGE_VERTEX_BIT;
        stages[0].module = vsm;
        stages[0].pName = "main";
        stages[1].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        stages[1].stage = VK_SHADER_STAGE_FRAGMENT_BIT;
        stages[1].module = fsm;
        stages[1].pName = "main";
        bind.binding = 0;
        bind.stride = sizeof(tri_vertex);
        bind.inputRate = VK_VERTEX_INPUT_RATE_VERTEX;
        attrs[0].location = 0; attrs[0].binding = 0; attrs[0].format = VK_FORMAT_R32G32_SFLOAT; attrs[0].offset = 0;
        attrs[1].location = 1; attrs[1].binding = 0; attrs[1].format = VK_FORMAT_R32G32B32_SFLOAT; attrs[1].offset = 8;
        memset(&vin, 0, sizeof vin);
        vin.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO;
        vin.vertexBindingDescriptionCount = 1;
        vin.pVertexBindingDescriptions = &bind;
        vin.vertexAttributeDescriptionCount = 2;
        vin.pVertexAttributeDescriptions = attrs;
        memset(&ia, 0, sizeof ia);
        ia.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO;
        ia.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
        memset(&vps, 0, sizeof vps);
        vps.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO;
        vps.viewportCount = 1;
        vps.scissorCount = 1;
        memset(&rs, 0, sizeof rs);
        rs.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO;
        rs.polygonMode = VK_POLYGON_MODE_FILL;
        rs.cullMode = VK_CULL_MODE_NONE;
        rs.frontFace = VK_FRONT_FACE_CLOCKWISE;
        rs.lineWidth = 1.0f;
        memset(&ms, 0, sizeof ms);
        ms.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO;
        ms.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;
        memset(&cba, 0, sizeof cba);
        cba.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT | VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT;
        memset(&cb, 0, sizeof cb);
        cb.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO;
        cb.attachmentCount = 1;
        cb.pAttachments = &cba;
        memset(&ds, 0, sizeof ds);
        ds.sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO;
        ds.dynamicStateCount = 2;
        ds.pDynamicStates = dyn;
        memset(&gp, 0, sizeof gp);
        gp.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO;
        gp.stageCount = 2;
        gp.pStages = stages;
        gp.pVertexInputState = &vin;
        gp.pInputAssemblyState = &ia;
        gp.pViewportState = &vps;
        gp.pRasterizationState = &rs;
        gp.pMultisampleState = &ms;
        gp.pColorBlendState = &cb;
        gp.pDynamicState = &ds;
        gp.layout = layout;
        gp.renderPass = rpass;
        VKCHECK(vkCreateGraphicsPipelines(dev, VK_NULL_HANDLE, 1, &gp, NULL, &pipe), "vkCreateGraphicsPipelines");
    }

    {
        VkBufferCreateInfo bci;
        VkMemoryAllocateInfo mai;
        uint32_t t, mt = UINT32_MAX;
        void *p;
        const VkMemoryPropertyFlags want = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        memset(&bci, 0, sizeof bci);
        bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        bci.size = sizeof tri_vertices;
        bci.usage = VK_BUFFER_USAGE_VERTEX_BUFFER_BIT;
        bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        VKCHECK(vkCreateBuffer(dev, &bci, NULL, &vbuf), "vkCreateBuffer");
        vkGetBufferMemoryRequirements(dev, vbuf, &mreq);
        vkGetPhysicalDeviceMemoryProperties(pdev, &mprops);
        for (t = 0; t < mprops.memoryTypeCount; t++)
            if ((mreq.memoryTypeBits & (1u << t)) && (mprops.memoryTypes[t].propertyFlags & want) == want) { mt = t; break; }
        if (mt == UINT32_MAX) tri_fail("no HOST_VISIBLE|HOST_COHERENT memory type for the vertex buffer");
        memset(&mai, 0, sizeof mai);
        mai.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
        mai.allocationSize = mreq.size;
        mai.memoryTypeIndex = mt;
        VKCHECK(vkAllocateMemory(dev, &mai, NULL, &vmem), "vkAllocateMemory");
        VKCHECK(vkBindBufferMemory(dev, vbuf, vmem, 0), "vkBindBufferMemory");
        VKCHECK(vkMapMemory(dev, vmem, 0, sizeof tri_vertices, 0, &p), "vkMapMemory");
        memcpy(p, tri_vertices, sizeof tri_vertices);
        vkUnmapMemory(dev, vmem);
    }

    if (!o.no_readback) {
        VkBufferCreateInfo bci;
        VkMemoryAllocateInfo mai;
        VkMemoryRequirements rreq;
        uint32_t t, mt = UINT32_MAX;
        void *p;
        const VkMemoryPropertyFlags want = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        memset(&bci, 0, sizeof bci);
        bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        bci.size = 8;
        bci.usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT;
        bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        VKCHECK(vkCreateBuffer(dev, &bci, NULL, &rb_buf), "vkCreateBuffer(readback)");
        vkGetBufferMemoryRequirements(dev, rb_buf, &rreq);
        for (t = 0; t < mprops.memoryTypeCount; t++)
            if ((rreq.memoryTypeBits & (1u << t)) && (mprops.memoryTypes[t].propertyFlags & want) == want) { mt = t; break; }
        if (mt == UINT32_MAX) tri_fail("no HOST_VISIBLE|HOST_COHERENT memory type for the readback buffer");
        memset(&mai, 0, sizeof mai);
        mai.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
        mai.allocationSize = rreq.size;
        mai.memoryTypeIndex = mt;
        VKCHECK(vkAllocateMemory(dev, &mai, NULL, &rb_mem), "vkAllocateMemory(readback)");
        VKCHECK(vkBindBufferMemory(dev, rb_buf, rb_mem, 0), "vkBindBufferMemory(readback)");
        VKCHECK(vkMapMemory(dev, rb_mem, 0, 8, 0, &p), "vkMapMemory(readback)");
        rb_map = (const unsigned char *)p;
    }

    {
        VkCommandPoolCreateInfo pci;
        VkCommandBufferAllocateInfo cai;
        VkSemaphoreCreateInfo sci;
        VkFenceCreateInfo fci;
        memset(&pci, 0, sizeof pci);
        pci.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
        pci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
        pci.queueFamilyIndex = qfam;
        VKCHECK(vkCreateCommandPool(dev, &pci, NULL, &pool), "vkCreateCommandPool");
        memset(&cai, 0, sizeof cai);
        cai.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
        cai.commandPool = pool;
        cai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        cai.commandBufferCount = MAX_FRAMES;
        VKCHECK(vkAllocateCommandBuffers(dev, &cai, cmds), "vkAllocateCommandBuffers");
        memset(&sci, 0, sizeof sci);
        sci.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;
        memset(&fci, 0, sizeof fci);
        fci.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO;
        fci.flags = VK_FENCE_CREATE_SIGNALED_BIT;
        for (i = 0; i < MAX_FRAMES; i++) {
            VKCHECK(vkCreateSemaphore(dev, &sci, NULL, &img_avail[i]), "vkCreateSemaphore");
            VKCHECK(vkCreateFence(dev, &fci, NULL, &inflight[i]), "vkCreateFence");
        }
    }

    tri_loop_begin(&o);
    for (frame = 0; frame < o.frames && tri_pump(); ) {
        uint32_t img;
        VkResult r;
        float rot[4];
        double t = tri_anim_time();
        VkCommandBufferBeginInfo bi;
        VkClearValue cv;
        VkRenderPassBeginInfo rbi;
        VkViewport vp;
        VkRect2D sc;
        VkDeviceSize off = 0;
        VkPipelineStageFlags wait_stage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
        VkSubmitInfo si;
        VkPresentInfoKHR pi;
        const char *rb_tag = tri_readback_tag(&o, frame);

        if (tri_take_resized()) need_recreate = 1;
        if (need_recreate) {
            recreates++;
            if (!recreate_swapchain()) { Sleep(16); continue; }
            need_recreate = 0;
        }
        r = vkWaitForFences(dev, 1, &inflight[f], VK_TRUE, 5000000000ull);
        if (r != VK_SUCCESS) tri_fail("vkWaitForFences: %s (%d)", vkres(r), (int)r);
        r = vkAcquireNextImageKHR(dev, swapchain, 5000000000ull, img_avail[f], VK_NULL_HANDLE, &img);
        if (r == VK_ERROR_OUT_OF_DATE_KHR) { need_recreate = 1; continue; }
        if (r != VK_SUCCESS && r != VK_SUBOPTIMAL_KHR) tri_fail("vkAcquireNextImageKHR: %s (%d)", vkres(r), (int)r);
        vkResetFences(dev, 1, &inflight[f]);

        tri_rotation(rot, (int)extent.width, (int)extent.height);
        vkResetCommandBuffer(cmds[f], 0);
        memset(&bi, 0, sizeof bi);
        bi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
        bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
        VKCHECK(vkBeginCommandBuffer(cmds[f], &bi), "vkBeginCommandBuffer");
        cv.color.float32[0] = 0.08f;
        cv.color.float32[1] = 0.08f;
        cv.color.float32[2] = (float)(0.16 + 0.1 * sin(t));
        cv.color.float32[3] = 1.0f;
        memset(&rbi, 0, sizeof rbi);
        rbi.sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO;
        rbi.renderPass = rpass;
        rbi.framebuffer = fbs[img];
        rbi.renderArea.extent = extent;
        rbi.clearValueCount = 1;
        rbi.pClearValues = &cv;
        vkCmdBeginRenderPass(cmds[f], &rbi, VK_SUBPASS_CONTENTS_INLINE);
        vkCmdBindPipeline(cmds[f], VK_PIPELINE_BIND_POINT_GRAPHICS, pipe);
        vp.x = 0; vp.y = 0; vp.width = (float)extent.width; vp.height = (float)extent.height;
        vp.minDepth = 0; vp.maxDepth = 1;
        sc.offset.x = 0; sc.offset.y = 0; sc.extent = extent;
        vkCmdSetViewport(cmds[f], 0, 1, &vp);
        vkCmdSetScissor(cmds[f], 0, 1, &sc);
        vkCmdBindVertexBuffers(cmds[f], 0, 1, &vbuf, &off);
        vkCmdPushConstants(cmds[f], layout, VK_SHADER_STAGE_VERTEX_BIT, 0, sizeof rot, rot);
        vkCmdDraw(cmds[f], 3, 1, 0, 0);
        vkCmdEndRenderPass(cmds[f]);
        if (rb_tag) {
            if (!g_rb_usage)
                tri_fail("readback %s: swapchain images do not support TRANSFER_SRC (rerun with --no-readback)", rb_tag);
            record_readback(cmds[f], images[img]);
        }
        VKCHECK(vkEndCommandBuffer(cmds[f]), "vkEndCommandBuffer");

        memset(&si, 0, sizeof si);
        si.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
        si.waitSemaphoreCount = 1;
        si.pWaitSemaphores = &img_avail[f];
        si.pWaitDstStageMask = &wait_stage;
        si.commandBufferCount = 1;
        si.pCommandBuffers = &cmds[f];
        si.signalSemaphoreCount = 1;
        si.pSignalSemaphores = &render_done[img];
        VKCHECK(vkQueueSubmit(queue, 1, &si, inflight[f]), "vkQueueSubmit");
        if (rb_tag) {
            r = vkWaitForFences(dev, 1, &inflight[f], VK_TRUE, 5000000000ull);
            if (r != VK_SUCCESS) tri_fail("readback %s: vkWaitForFences: %s (%d)", rb_tag, vkres(r), (int)r);
            tri_readback_check(rb_tag, rb_pixel(0), rb_pixel(1),
                               tri_rgb8(cv.color.float32[0], cv.color.float32[1], cv.color.float32[2]));
        }

        memset(&pi, 0, sizeof pi);
        pi.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR;
        pi.waitSemaphoreCount = 1;
        pi.pWaitSemaphores = &render_done[img];
        pi.swapchainCount = 1;
        pi.pSwapchains = &swapchain;
        pi.pImageIndices = &img;
        r = vkQueuePresentKHR(queue, &pi);
        if (r == VK_ERROR_OUT_OF_DATE_KHR || r == VK_SUBOPTIMAL_KHR) need_recreate = 1;
        else if (r != VK_SUCCESS) tri_fail("vkQueuePresentKHR: %s (%d)", vkres(r), (int)r);
        tri_frame_done();
        frame++;
        f = (f + 1) % MAX_FRAMES;
    }
    vkDeviceWaitIdle(dev);
    if (recreates) tri_kv("vk_swapchain_recreates", "%d", recreates);

    tri_report(&o, adapter, (int)extent.width, (int)extent.height);

    for (i = 0; i < MAX_FRAMES; i++) {
        vkDestroySemaphore(dev, img_avail[i], NULL);
        vkDestroyFence(dev, inflight[i], NULL);
    }
    vkDestroyCommandPool(dev, pool, NULL);
    vkDestroyBuffer(dev, vbuf, NULL);
    vkFreeMemory(dev, vmem, NULL);
    if (rb_buf) vkDestroyBuffer(dev, rb_buf, NULL);
    if (rb_mem) vkFreeMemory(dev, rb_mem, NULL);
    vkDestroyPipeline(dev, pipe, NULL);
    vkDestroyPipelineLayout(dev, layout, NULL);
    vkDestroyShaderModule(dev, vsm, NULL);
    vkDestroyShaderModule(dev, fsm, NULL);
    destroy_swapchain_resources();
    vkDestroySwapchainKHR(dev, swapchain, NULL);
    vkDestroyRenderPass(dev, rpass, NULL);
    vkDestroyDevice(dev, NULL);
    vkDestroySurfaceKHR(inst, surf, NULL);
    vkDestroyInstance(inst, NULL);
    DestroyWindow(g_hwnd);
    tri_restore_display_mode();
    return 0;
}

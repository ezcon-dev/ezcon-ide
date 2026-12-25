// Cầu nối tới simulator của Apple, dùng đúng các framework mà Simulator.app dùng (CoreSimulator, SimulatorKit).
// Các framework này nằm trong Xcode của người dùng nên phải nạp lúc chạy, và mọi lời gọi đều đi qua tên hàm:
// Xcode đổi cấu trúc thì báo lỗi rõ chứ không làm sập app.
#import <AppKit/AppKit.h>
#import <IOSurface/IOSurface.h>
#import <dlfcn.h>
#import <mach/mach.h>
#import <objc/message.h>
#import <stdatomic.h>

#define CALL(R, ...) ((R (*)(id, SEL, ##__VA_ARGS__))objc_msgSend)
#define S(x) sel_getUid(x)

typedef void *(*MouseFn)(CGPoint *, CGPoint *, uint32_t, long, long, double, double);
typedef void *(*ButtonFn)(int, int, int);
typedef void *(*KeyFn)(int, int);
typedef void (*Woke)(void *);
typedef void (*Take)(void *, const uint8_t *, size_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t);

static MouseFn mouse;
static ButtonFn button;
static KeyFn keyboard;

@interface EsuSim : NSObject {
@public
    id device, screen, hid;
    NSUUID *uuid;
    dispatch_queue_t queue;
    Woke woke;
    void *ctx;
    atomic_uint frames;
    // Vùng đã đổi mà bên vẽ chưa lấy. Giữ bằng @synchronized(self).
    CGRect dirty;
    uint32_t w, h;
}
@end
@implementation EsuSim
@end

static char *copy(NSString *s) { return strdup(s.UTF8String ?: ""); }
static bool fail(char **err, NSString *s) { if (err) *err = copy(s); return false; }

static bool load(NSString *dev, char **err) {
    static bool ready;
    @synchronized([NSProcessInfo processInfo]) {
        if (ready) return true;
        if (!dlopen("/Library/Developer/PrivateFrameworks/CoreSimulator.framework/CoreSimulator", RTLD_NOW)) return fail(err, @(dlerror()));
        void *kit = dlopen([dev stringByAppendingString:@"/Library/PrivateFrameworks/SimulatorKit.framework/SimulatorKit"].UTF8String, RTLD_NOW);
        if (!kit) return fail(err, @(dlerror()));
        mouse = (MouseFn)dlsym(kit, "IndigoHIDMessageForMouseNSEvent");
        button = (ButtonFn)dlsym(kit, "IndigoHIDMessageForButton");
        keyboard = (KeyFn)dlsym(kit, "IndigoHIDMessageForKeyboardArbitrary");
        if (!mouse || !button || !keyboard) return fail(err, @"SimulatorKit thiếu hàm gửi thao tác");
        return ready = true;
    }
}

static void spoil(EsuSim *s, CGRect r) {
    @synchronized(s) { s->dirty = CGRectUnion(s->dirty, r); }
    atomic_fetch_add(&s->frames, 1);
    if (s->woke) s->woke(s->ctx);
}

void esu_sim_close(void *p) {
    if (!p) return;
    EsuSim *s = CFBridgingRelease(p);
    @try {
        CALL(void, id)(s->screen, S("unregisterDamageRectanglesCallbackWithUUID:"), s->uuid);
        CALL(void, id)(s->screen, S("unregisterIOSurfacesChangeCallbackWithUUID:"), s->uuid);
    } @catch (NSException *e) {}
    // Chờ các lời báo đang chạy dở xong, để `ctx` không bị dùng sau khi giải phóng.
    @synchronized(s) { s->woke = NULL; }
    dispatch_sync(s->queue, ^{});
}

void *esu_sim_open(const char *dev, const char *udid, Woke woke, void *ctx, char **err) {
    @autoreleasepool { @try {
        if (!load(@(dev), err)) return NULL;
        NSError *e = nil;
        id service = CALL(id, id, NSError **)((id)objc_getClass("SimServiceContext"), S("sharedServiceContextForDeveloperDir:error:"), @(dev), &e);
        id set = service ? CALL(id, NSError **)(service, S("defaultDeviceSetWithError:"), &e) : nil;
        EsuSim *s = [EsuSim new];
        for (id d in CALL(id)(set, S("devices"))) if ([[CALL(id)(d, S("UDID")) UUIDString] isEqual:@(udid)]) s->device = d;
        if (!s->device) return fail(err, e.localizedDescription ?: @"Không tìm thấy máy ảo này"), NULL;
        for (id port in CALL(id)(CALL(id)(s->device, S("io")), S("ioPorts"))) {
            id d = CALL(id)(port, S("descriptor"));
            if (![d respondsToSelector:S("framebufferSurface")] || !CALL(id)(d, S("framebufferSurface"))) continue;
            id state = [d respondsToSelector:S("state")] ? CALL(id)(d, S("state")) : nil;
            // 0 là màn hình chính; máy còn có cổng cho màn hình ngoài.
            if (state && [state respondsToSelector:S("displayClass")] && CALL(unsigned short)(state, S("displayClass")) != 0) continue;
            s->screen = d;
            break;
        }
        if (!s->screen) return fail(err, @"Máy ảo chưa có hình"), NULL;
        s->hid = CALL(id, id, NSError **)([objc_getClass("SimulatorKit.SimDeviceLegacyHIDClient") alloc], S("initWithDevice:error:"), s->device, &e);
        if (!s->hid) return fail(err, e.localizedDescription ?: @"Không gửi được thao tác vào máy ảo"), NULL;
        s->queue = dispatch_queue_create("ide.esu.sim", DISPATCH_QUEUE_SERIAL);
        s->uuid = [NSUUID UUID];
        s->ctx = ctx;
        s->woke = woke;
        s->dirty = CGRectInfinite;
        __weak EsuSim *weak = s;
        dispatch_queue_t q = s->queue;
        CALL(void, id, id)(s->screen, S("registerCallbackWithUUID:damageRectanglesCallback:"), s->uuid, ^(NSArray *rects) {
            CGRect all = CGRectNull;
            for (NSValue *v in rects) all = CGRectUnion(all, [v isKindOfClass:NSValue.class] ? v.rectValue : CGRectInfinite);
            dispatch_async(q, ^{ EsuSim *s = weak; if (s) spoil(s, CGRectIsNull(all) ? CGRectInfinite : all); });
        });
        CALL(void, id, id)(s->screen, S("registerCallbackWithUUID:ioSurfacesChangeCallback:"), s->uuid, ^(__unused id a, __unused id b) {
            dispatch_async(q, ^{ EsuSim *s = weak; if (s) spoil(s, CGRectInfinite); });
        });
        return (void *)CFBridgingRetain(s);
    } @catch (NSException *x) { return fail(err, x.reason ?: x.name), NULL; } }
}

uint32_t esu_sim_frames(void *p) { return atomic_load(&((__bridge EsuSim *)p)->frames); }

// Đưa vùng vừa đổi cho bên vẽ. Trả về false khi không có gì mới.
bool esu_sim_frame(void *p, bool all, Take take, void *ctx) {
    @autoreleasepool { @try {
        EsuSim *s = (__bridge EsuSim *)p;
        id keep = CALL(id)(s->screen, S("framebufferSurface"));
        IOSurfaceRef f = (__bridge IOSurfaceRef)keep;
        if (!f || IOSurfaceGetPixelFormat(f) != 'BGRA') return false;
        uint32_t w = (uint32_t)IOSurfaceGetWidth(f), h = (uint32_t)IOSurfaceGetHeight(f);
        CGRect r;
        @synchronized(s) {
            if (all || s->w != w || s->h != h) s->dirty = CGRectInfinite;
            r = CGRectIntersection(CGRectIsInfinite(s->dirty) ? CGRectMake(0, 0, w, h) : CGRectIntegral(s->dirty), CGRectMake(0, 0, w, h));
            s->dirty = CGRectNull;
            s->w = w; s->h = h;
        }
        if (CGRectIsEmpty(r) || IOSurfaceLock(f, kIOSurfaceLockReadOnly, NULL) != 0) return false;
        take(ctx, IOSurfaceGetBaseAddress(f), IOSurfaceGetBytesPerRow(f), w, h, r.origin.x, r.origin.y, r.size.width, r.size.height);
        IOSurfaceUnlock(f, kIOSurfaceLockReadOnly, NULL);
        return true;
    } @catch (NSException *x) { return false; } }
}

static void post(EsuSim *s, void *m) {
    // Kéo nhanh hơn 60 lần mỗi giây thì hàm của Apple tự bỏ bớt và trả về NULL.
    if (m) CALL(void, void *, BOOL, id, id)(s->hid, S("sendWithMessage:freeWhenDone:completionQueue:completion:"), m, YES, s->queue, nil);
}

// Toạ độ từ 0 tới 1 theo khung hình gốc (dọc). phase: 0 chạm, 1 kéo, 2 nhấc. edge: 3 là vuốt từ mép dưới.
bool esu_sim_touch(void *p, int phase, int fingers, double x0, double y0, double x1, double y1, int edge) {
    @autoreleasepool { @try {
        CGPoint a = {x0, y0}, b = {x1, y1};
        long kinds[] = {NSEventTypeLeftMouseDown, NSEventTypeLeftMouseDragged, NSEventTypeLeftMouseUp};
        post((__bridge EsuSim *)p, mouse(&a, fingers > 1 ? &b : NULL, 0x32, kinds[phase % 3], edge, 1, 1));
        return true;
    } @catch (NSException *x) { return false; } }
}

bool esu_sim_button(void *p, int which, bool down) {
    @autoreleasepool { @try { post((__bridge EsuSim *)p, button(which, down ? 1 : 2, 0x33)); return true; } @catch (NSException *x) { return false; } }
}

// Mã phím theo bảng USB HID.
bool esu_sim_key(void *p, int usage, bool down) {
    @autoreleasepool { @try { post((__bridge EsuSim *)p, keyboard(usage, down ? 1 : 2)); return true; } @catch (NSException *x) { return false; } }
}

// Xoay máy: 1 dọc, 2 dọc ngược, 3 nằm ngang (cạnh phải lên trên), 4 nằm ngang ngược lại.
bool esu_sim_orient(void *p, int orientation, char **err) {
    @autoreleasepool { @try {
        EsuSim *s = (__bridge EsuSim *)p;
        NSError *e = nil;
        mach_port_t port = CALL(mach_port_t, id, NSError **)(s->device, S("lookup:error:"), @"PurpleWorkspacePort", &e);
        if (!port) return fail(err, e.localizedDescription ?: @"Máy ảo không nhận lệnh xoay");
        struct { mach_msg_header_t head; uint8_t body[0x70 - sizeof(mach_msg_header_t)]; } m = {0};
        uint8_t *raw = (uint8_t *)&m;
        *(uint32_t *)(raw + 0x18) = 50 | 0x20000;
        *(uint32_t *)(raw + 0x48) = 4;
        *(uint32_t *)(raw + 0x4c) = (uint32_t)orientation;
        m.head.msgh_bits = MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0);
        m.head.msgh_size = 0x6c;
        m.head.msgh_remote_port = port;
        m.head.msgh_id = 0x7b;
        kern_return_t k = mach_msg(&m.head, MACH_SEND_MSG | MACH_SEND_TIMEOUT, m.head.msgh_size, 0, MACH_PORT_NULL, 1000, MACH_PORT_NULL);
        return k == KERN_SUCCESS || fail(err, @(mach_error_string(k)));
    } @catch (NSException *x) { return fail(err, x.reason ?: x.name); } }
}

// ---- Cây giao diện ----

@interface EsuEyes : NSObject
@end
static NSMutableDictionary *asked;
@implementation EsuEyes
- (id (^)(id))accessibilityTranslationDelegateBridgeCallbackWithToken:(NSString *)token {
    id device; @synchronized(asked) { device = asked[token]; }
    return ^id(id request) {
        __block id out = nil;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        if (device) {
            CALL(void, id, id, id)(device, S("sendAccessibilityRequestAsync:completionQueue:completionHandler:"), request, dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^(id r) { out = r; dispatch_semaphore_signal(done); });
            dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
        }
        return out ?: CALL(id)((id)objc_getClass("AXPTranslatorResponse"), S("emptyResponse"));
    };
}
- (CGRect)accessibilityTranslationConvertPlatformFrameToSystem:(CGRect)r withToken:(id)t { return r; }
- (id)accessibilityTranslationRootParentWithToken:(id)t { return nil; }
@end

static NSString *text(id v) { return [v isKindOfClass:NSString.class] ? v : [v isKindOfClass:NSAttributedString.class] ? [v string] : [v isKindOfClass:NSNumber.class] ? [v stringValue] : @""; }

static NSDictionary *look(NSAccessibilityElement *e, NSString *token, int depth, int *left) {
    CALL(void, id)(CALL(id)(e, S("translation")), S("setBridgeDelegateToken:"), token);
    CGRect f = e.accessibilityFrame;
    NSMutableArray *kids = [NSMutableArray new];
    if (depth < 60) for (id k in e.accessibilityChildren) if (--*left > 0) [kids addObject:look(k, token, depth + 1, left)];
    return @{@"role": text(e.accessibilityRole), @"label": text(e.accessibilityLabel), @"value": text(e.accessibilityValue), @"id": text(e.accessibilityIdentifier),
             @"enabled": @(e.isAccessibilityEnabled), @"frame": @[@(f.origin.x), @(f.origin.y), @(f.size.width), @(f.size.height)], @"children": kids};
}

// JSON của app đang hiện trên màn hình, hoặc của riêng phần tử nằm trên cùng tại (x, y) khi `point`. NULL khi không đọc được.
char *esu_sim_tree(void *p, bool point, double x, double y, char **err) {
    @autoreleasepool { @try {
        static id translator; static EsuEyes *eyes; static dispatch_once_t once;
        dispatch_once(&once, ^{
            asked = [NSMutableDictionary new];
            if (!dlopen("/System/Library/PrivateFrameworks/AccessibilityPlatformTranslation.framework/AccessibilityPlatformTranslation", RTLD_NOW)) return;
            translator = CALL(id)((id)objc_getClass("AXPTranslator"), S("sharedInstance"));
            eyes = [EsuEyes new];
            CALL(void, id)(translator, S("setBridgeTokenDelegate:"), eyes);
            CALL(void, BOOL)(translator, S("setSupportsDelegateTokens:"), YES);
        });
        if (!translator) return fail(err, @"macOS này không đọc được giao diện của máy ảo"), NULL;
        NSString *token = [NSUUID UUID].UUIDString;
        @synchronized(asked) { asked[token] = ((__bridge EsuSim *)p)->device; }
        char *out = NULL;
        @try {
            id found = point ? CALL(id, CGPoint, unsigned, id)(translator, S("objectAtPoint:displayId:bridgeDelegateToken:"), CGPointMake(x, y), 0, token)
                             : CALL(id, unsigned, id)(translator, S("frontmostApplicationWithDisplayId:bridgeDelegateToken:"), 0, token);
            if (found) {
                CALL(void, id)(found, S("setBridgeDelegateToken:"), token);
                int left = point ? 1 : 3000;
                NSDictionary *t = look(CALL(id, id)(translator, S("macPlatformElementFromTranslation:"), found), token, 0, &left);
                NSData *d = [NSJSONSerialization dataWithJSONObject:t options:0 error:nil];
                if (d) out = copy([[NSString alloc] initWithData:d encoding:NSUTF8StringEncoding]);
            }
        } @finally { @synchronized(asked) { [asked removeObjectForKey:token]; } }
        if (!out) fail(err, @"Máy ảo chưa sẵn sàng để đọc giao diện");
        return out;
    } @catch (NSException *x) { return fail(err, x.reason ?: x.name), NULL; } }
}

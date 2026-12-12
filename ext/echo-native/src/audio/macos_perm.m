#import <AVFoundation/AVFoundation.h>
#import <CoreAudio/CoreAudio.h>
#import <Foundation/Foundation.h>
#import <IOKit/IOKitLib.h>
#import <dispatch/dispatch.h>

typedef struct {
    int auth_status;
    int has_usage_desc;
    int clamshell_closed;
    int is_builtin;
    int is_alive;
    int is_muted;
    int volume_zero;
} EchoMacosAudioDiag;

int echo_macos_mic_auth_status(void) {
    return (int)[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
}

static int echo_has_usage_description(NSString *key) {
    id val = [[NSBundle mainBundle] objectForInfoDictionaryKey:key];
    return [val isKindOfClass:[NSString class]] && [(NSString *)val length] > 0;
}

int echo_macos_has_mic_usage_desc(void) {
    return echo_has_usage_description(@"NSMicrophoneUsageDescription");
}

int echo_macos_system_audio_capture_status(void) {
    // The release runner links without the compiler runtime used by @available.
    NSOperatingSystemVersion minimum = {14, 6, 0};
    if (![[NSProcessInfo processInfo] isOperatingSystemAtLeastVersion:minimum]) return 0;
    return echo_has_usage_description(@"NSAudioCaptureUsageDescription") ? 1 : -1;
}

int echo_macos_request_mic_access(void) {
    AVAuthorizationStatus status = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    if (status == AVAuthorizationStatusAuthorized) {
        return 1;
    }
    if (status == AVAuthorizationStatusDenied || status == AVAuthorizationStatusRestricted) {
        return 0;
    }
    if (!echo_macos_has_mic_usage_desc()) {
        return -1;
    }

    __block BOOL granted = NO;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL ok) {
        granted = ok;
        dispatch_semaphore_signal(sem);
    }];
    dispatch_semaphore_wait(sem, DISPATCH_TIME_FOREVER);
    return granted ? 1 : 0;
}

static int echo_device_has_input_channels(AudioDeviceID dev) {
    AudioObjectPropertyAddress addr = {
        kAudioDevicePropertyStreamConfiguration,
        kAudioObjectPropertyScopeInput,
        kAudioObjectPropertyElementMain
    };
    UInt32 size = 0;
    if (AudioObjectGetPropertyDataSize(dev, &addr, 0, NULL, &size) != noErr || size == 0) {
        return 0;
    }
    AudioBufferList *list = (AudioBufferList *)malloc(size);
    if (!list) return 0;
    int ch = 0;
    if (AudioObjectGetPropertyData(dev, &addr, 0, NULL, &size, list) == noErr) {
        for (UInt32 i = 0; i < list->mNumberBuffers; i++) {
            ch += (int)list->mBuffers[i].mNumberChannels;
        }
    }
    free(list);
    return ch > 0;
}

static AudioDeviceID echo_find_input_device(const char *target_name) {
    AudioDeviceID def_id = kAudioObjectUnknown;
    UInt32 size = sizeof(AudioDeviceID);
    AudioObjectPropertyAddress def_addr = {
        kAudioHardwarePropertyDefaultInputDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    AudioObjectGetPropertyData(kAudioObjectSystemObject, &def_addr, 0, NULL, &size, &def_id);

    if (!target_name || target_name[0] == '\0' || strcmp(target_name, "default") == 0) {
        return def_id;
    }

    NSString *wanted = [NSString stringWithUTF8String:target_name];
    if (!wanted) return def_id;

    AudioObjectPropertyAddress list_addr = {
        kAudioHardwarePropertyDevices,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    UInt32 list_size = 0;
    if (AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &list_addr, 0, NULL, &list_size) != noErr || list_size == 0) {
        return def_id;
    }
    UInt32 count = list_size / sizeof(AudioDeviceID);
    AudioDeviceID *devs = (AudioDeviceID *)malloc(list_size);
    if (!devs) return def_id;

    AudioDeviceID matched = def_id;
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &list_addr, 0, NULL, &list_size, devs) == noErr) {
        for (UInt32 i = 0; i < count; i++) {
            if (!echo_device_has_input_channels(devs[i])) continue;
            CFStringRef cf_name = NULL;
            UInt32 nsize = sizeof(CFStringRef);
            AudioObjectPropertyAddress name_addr = {
                kAudioObjectPropertyName,
                kAudioObjectPropertyScopeGlobal,
                kAudioObjectPropertyElementMain
            };
            if (AudioObjectGetPropertyData(devs[i], &name_addr, 0, NULL, &nsize, &cf_name) == noErr && cf_name) {
                NSString *name = (__bridge_transfer NSString *)cf_name;
                if ([name isEqualToString:wanted]) {
                    matched = devs[i];
                    break;
                }
            }
        }
    }
    free(devs);
    return matched;
}

static int echo_read_clamshell_closed(void) {
    io_service_t service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOPMrootDomain"));
    if (!service) return 0;
    CFTypeRef prop = IORegistryEntryCreateCFProperty(service, CFSTR("AppleClamshellState"), kCFAllocatorDefault, 0);
    IOObjectRelease(service);
    if (!prop) return 0;
    int closed = 0;
    if (CFGetTypeID(prop) == CFBooleanGetTypeID()) {
        closed = CFBooleanGetValue((CFBooleanRef)prop) ? 1 : 0;
    }
    CFRelease(prop);
    return closed;
}

void echo_macos_inspect_input_device(const char *device_name, EchoMacosAudioDiag *out) {
    if (!out) return;
    out->auth_status = echo_macos_mic_auth_status();
    out->has_usage_desc = echo_macos_has_mic_usage_desc();
    out->clamshell_closed = echo_read_clamshell_closed();
    out->is_builtin = 0;
    out->is_alive = 1;
    out->is_muted = 0;
    out->volume_zero = 0;

    AudioDeviceID dev = echo_find_input_device(device_name);
    if (dev == kAudioObjectUnknown) {
        out->is_alive = 0;
        return;
    }

    UInt32 transport = 0;
    UInt32 tsize = sizeof(UInt32);
    AudioObjectPropertyAddress taddr = {
        kAudioDevicePropertyTransportType,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    if (AudioObjectGetPropertyData(dev, &taddr, 0, NULL, &tsize, &transport) == noErr) {
        out->is_builtin = (transport == kAudioDeviceTransportTypeBuiltIn) ? 1 : 0;
    }

    UInt32 alive = 1;
    UInt32 asize = sizeof(UInt32);
    AudioObjectPropertyAddress aaddr = {
        kAudioDevicePropertyDeviceIsAlive,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    if (AudioObjectGetPropertyData(dev, &aaddr, 0, NULL, &asize, &alive) == noErr) {
        out->is_alive = alive ? 1 : 0;
    }

    AudioObjectPropertyElement elems[2] = { kAudioObjectPropertyElementMain, 1 };
    for (int i = 0; i < 2; i++) {
        AudioObjectPropertyAddress maddr = {
            kAudioDevicePropertyMute,
            kAudioObjectPropertyScopeInput,
            elems[i]
        };
        if (AudioObjectHasProperty(dev, &maddr)) {
            UInt32 muted = 0;
            UInt32 msize = sizeof(UInt32);
            if (AudioObjectGetPropertyData(dev, &maddr, 0, NULL, &msize, &muted) == noErr && muted != 0) {
                out->is_muted = 1;
                break;
            }
        }
    }

    for (int i = 0; i < 2; i++) {
        AudioObjectPropertyAddress vaddr = {
            kAudioDevicePropertyVolumeScalar,
            kAudioObjectPropertyScopeInput,
            elems[i]
        };
        if (AudioObjectHasProperty(dev, &vaddr)) {
            Float32 vol = 1.0f;
            UInt32 vsize = sizeof(Float32);
            if (AudioObjectGetPropertyData(dev, &vaddr, 0, NULL, &vsize, &vol) == noErr && vol < 0.01f) {
                out->volume_zero = 1;
                break;
            }
        }
    }
}

// The whole computer's usage. None of it needs root, unlike powermetrics.
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOKitLib.h>
#include <IOKit/ps/IOPowerSources.h>
#include <IOKit/ps/IOPSKeys.h>
#include <mach/mach.h>
#include <stdint.h>
#include <sys/sysctl.h>

int trm_system_cpu(uint64_t *busy, uint64_t *total) {
    host_cpu_load_info_data_t load;
    mach_msg_type_number_t count = HOST_CPU_LOAD_INFO_COUNT;
    mach_port_t host = mach_host_self();
    kern_return_t result = host_statistics(host, HOST_CPU_LOAD_INFO, (host_info_t)&load, &count);
    mach_port_deallocate(mach_task_self(), host);
    if (result != KERN_SUCCESS) return -1;
    *busy = (uint64_t)load.cpu_ticks[CPU_STATE_USER] + load.cpu_ticks[CPU_STATE_SYSTEM] + load.cpu_ticks[CPU_STATE_NICE];
    *total = *busy + load.cpu_ticks[CPU_STATE_IDLE];
    return 0;
}

// Activity Monitor's "Memory Used": app memory, wired and compressed. File
// caches are left out, since macOS gives them up when memory runs short.
int trm_system_memory(uint64_t *used, uint64_t *total) {
    vm_statistics64_data_t vm;
    mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
    mach_port_t host = mach_host_self();
    kern_return_t result = host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&vm, &count);
    mach_port_deallocate(mach_task_self(), host);
    size_t size = sizeof(*total);
    if (result != KERN_SUCCESS || sysctlbyname("hw.memsize", total, &size, NULL, 0) != 0) return -1;
    uint64_t app = vm.internal_page_count > vm.purgeable_count ? vm.internal_page_count - vm.purgeable_count : 0;
    *used = (app + vm.wire_count + vm.compressor_page_count) * vm_kernel_page_size;
    return 0;
}

int trm_system_gpu(double *percent) {
    io_iterator_t accelerators;
    if (IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching("IOAccelerator"), &accelerators) != KERN_SUCCESS)
        return -1;
    double sum = 0;
    int found = 0;
    for (io_object_t gpu; (gpu = IOIteratorNext(accelerators)); IOObjectRelease(gpu)) {
        CFDictionaryRef statistics = IORegistryEntryCreateCFProperty(gpu, CFSTR("PerformanceStatistics"), kCFAllocatorDefault, 0);
        if (!statistics) continue;
        if (CFGetTypeID(statistics) == CFDictionaryGetTypeID()) {
            CFNumberRef number = CFDictionaryGetValue(statistics, CFSTR("Device Utilization %"));
            double value;
            if (number && CFGetTypeID(number) == CFNumberGetTypeID() && CFNumberGetValue(number, kCFNumberDoubleType, &value)) {
                sum += value;
                found++;
            }
        }
        CFRelease(statistics);
    }
    IOObjectRelease(accelerators);
    if (!found) return -1;
    *percent = sum / found;
    return 0;
}

int trm_system_power(double *battery, int *ac) {
    CFTypeRef info = IOPSCopyPowerSourcesInfo();
    if (!info) return -1;
    CFStringRef source = IOPSGetProvidingPowerSourceType(info);
    *ac = source && CFEqual(source, CFSTR(kIOPMACPowerKey));
    CFArrayRef list = IOPSCopyPowerSourcesList(info);
    for (CFIndex i = 0; list && i < CFArrayGetCount(list); i++) {
        CFDictionaryRef item = IOPSGetPowerSourceDescription(info, CFArrayGetValueAtIndex(list, i));
        if (!item) continue;
        CFStringRef type = CFDictionaryGetValue(item, CFSTR(kIOPSTypeKey));
        CFNumberRef now = CFDictionaryGetValue(item, CFSTR(kIOPSCurrentCapacityKey));
        CFNumberRef full = CFDictionaryGetValue(item, CFSTR(kIOPSMaxCapacityKey));
        double current, maximum;
        if (type && CFEqual(type, CFSTR(kIOPSInternalBatteryType)) && now && full
            && CFNumberGetValue(now, kCFNumberDoubleType, &current)
            && CFNumberGetValue(full, kCFNumberDoubleType, &maximum) && maximum > 0)
            *battery = current / maximum * 100;
    }
    if (list) CFRelease(list);
    CFRelease(info);
    return 0;
}

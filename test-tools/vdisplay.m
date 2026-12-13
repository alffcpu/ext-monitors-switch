// Test-only helper: creates a virtual external display (private CGVirtualDisplay API).
// The display lives while this process runs. Usage: vdisplay [seconds]
#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
@interface CGVirtualDisplayDescriptor : NSObject
@property(retain) dispatch_queue_t queue; @property(retain) NSString *name;
@property unsigned int maxPixelsWide, maxPixelsHigh, vendorID, productID, serialNum;
@property CGSize sizeInMillimeters;
@end
@interface CGVirtualDisplayMode : NSObject
- (instancetype)initWithWidth:(unsigned)w height:(unsigned)h refreshRate:(double)r;
@end
@interface CGVirtualDisplaySettings : NSObject
@property unsigned int hiDPI; @property(retain) NSArray *modes;
@end
@interface CGVirtualDisplay : NSObject
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)d;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)s;
@property(readonly) CGDirectDisplayID displayID;
@end
int main(int argc, char **argv) {
  @autoreleasepool {
    CGVirtualDisplayDescriptor *d = [CGVirtualDisplayDescriptor new];
    d.queue = dispatch_get_main_queue(); d.name = @"EMS Test Display";
    d.maxPixelsWide = 1920; d.maxPixelsHigh = 1080; d.sizeInMillimeters = CGSizeMake(530, 300);
    d.vendorID = 0xEEEE; d.productID = 0x0001; d.serialNum = 0x0042;
    CGVirtualDisplay *v = [[CGVirtualDisplay alloc] initWithDescriptor:d];
    if (!v) { fprintf(stderr, "create failed\n"); return 1; }
    CGVirtualDisplaySettings *s = [CGVirtualDisplaySettings new];
    s.hiDPI = 0; s.modes = @[[[CGVirtualDisplayMode alloc] initWithWidth:1920 height:1080 refreshRate:60]];
    if (![v applySettings:s]) { fprintf(stderr, "applySettings failed\n"); return 1; }
    printf("virtual display id=%u\n", v.displayID); fflush(stdout);
    double secs = argc > 1 ? atof(argv[1]) : 600;
    [[NSRunLoop mainRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:secs]];
    (void)v;
  }
  return 0;
}

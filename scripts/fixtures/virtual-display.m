// A display that exists only for a check (plan 283): beside the real ones,
// and gone with this process. It starts with a wallpaper and a menu bar and no
// windows, so a check that has to record a whole display can lay its own
// picture over this one instead of over someone's work.
//
//   cc -fobjc-arc -framework Foundation -framework CoreGraphics \
//      scripts/fixtures/virtual-display.m -o virtual-display
//   ./virtual-display 1920 1080
//
// It prints the display's id once macOS lists it, and ends when its standard
// input closes: a check that dies takes the display with it.
//
// CGVirtualDisplay is CoreGraphics' own class without a public header. It is
// used here only, never in Videorc.

#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>

@interface CGVirtualDisplayMode : NSObject
- (instancetype)initWithWidth:(unsigned int)width
                       height:(unsigned int)height
                  refreshRate:(double)refreshRate;
@end

@interface CGVirtualDisplaySettings : NSObject
@property(nonatomic) unsigned int hiDPI;
@property(nonatomic, strong) NSArray<CGVirtualDisplayMode *> *modes;
@end

@interface CGVirtualDisplayDescriptor : NSObject
@property(nonatomic, strong) dispatch_queue_t queue;
@property(nonatomic, copy) NSString *name;
@property(nonatomic) unsigned int maxPixelsWide;
@property(nonatomic) unsigned int maxPixelsHigh;
@property(nonatomic) CGSize sizeInMillimeters;
@property(nonatomic) unsigned int vendorID;
@property(nonatomic) unsigned int productID;
@property(nonatomic) unsigned int serialNum;
@end

@interface CGVirtualDisplay : NSObject
@property(nonatomic, readonly) CGDirectDisplayID displayID;
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)descriptor;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)settings;
@end

static BOOL listed(CGDirectDisplayID id) {
  CGDirectDisplayID displays[32];
  uint32_t count = 0;
  if (CGGetActiveDisplayList(32, displays, &count) != kCGErrorSuccess) return NO;
  for (uint32_t at = 0; at < count; at++)
    if (displays[at] == id) return YES;
  return NO;
}

int main(int argc, const char *argv[]) {
  @autoreleasepool {
    const unsigned int width = argc > 1 ? (unsigned int)atoi(argv[1]) : 1920;
    const unsigned int height = argc > 2 ? (unsigned int)atoi(argv[2]) : 1080;
    Class descriptorClass = NSClassFromString(@"CGVirtualDisplayDescriptor");
    Class displayClass = NSClassFromString(@"CGVirtualDisplay");
    Class settingsClass = NSClassFromString(@"CGVirtualDisplaySettings");
    Class modeClass = NSClassFromString(@"CGVirtualDisplayMode");
    if (!descriptorClass || !displayClass || !settingsClass || !modeClass) {
      fprintf(stderr, "this macOS has no virtual displays\n");
      return 2;
    }
    CGVirtualDisplayDescriptor *descriptor = [[descriptorClass alloc] init];
    descriptor.queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
    descriptor.name = @"Videorc test display";
    descriptor.maxPixelsWide = width;
    descriptor.maxPixelsHigh = height;
    descriptor.sizeInMillimeters = CGSizeMake(width * 0.25, height * 0.25);
    descriptor.vendorID = 0x5643;
    descriptor.productID = 0x0283;
    descriptor.serialNum = 1;
    CGVirtualDisplay *display = [[displayClass alloc] initWithDescriptor:descriptor];
    CGVirtualDisplaySettings *settings = [[settingsClass alloc] init];
    settings.hiDPI = 0;
    settings.modes = @[ [[modeClass alloc] initWithWidth:width height:height refreshRate:60] ];
    if (!display || ![display applySettings:settings]) {
      fprintf(stderr, "macOS refused the virtual display\n");
      return 3;
    }
    for (int tries = 0; tries < 100 && !listed(display.displayID); tries++) usleep(50000);
    if (!listed(display.displayID)) {
      fprintf(stderr, "macOS never listed the virtual display\n");
      return 4;
    }
    printf("%u\n", display.displayID);
    fflush(stdout);
    char byte;
    while (read(STDIN_FILENO, &byte, 1) > 0) {
    }
    // Held to here: the display lives as long as this object.
    [display self];
  }
  return 0;
}

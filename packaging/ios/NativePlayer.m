// Native video player for iOS, built on MobileVLCKit.
//
// Rust calls the C functions at the bottom (src/player/native.rs). The player is a full-screen
// view controller with its own controls, so Slint draws nothing while a video plays.

#import <AVFoundation/AVFoundation.h>
#import <MobileVLCKit/MobileVLCKit.h>
#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <os/proc.h>

// Implemented in Rust (src/ios.rs).
extern void xtream_native_progress(long index, double position, double duration, int closed);
extern void xtream_sync_folder_chosen(const char *name);
extern void xtream_log_line(const char *line);

static void XtreamLog(NSString *format, ...) {
    va_list args;
    va_start(args, format);
    NSString *msg = [[NSString alloc] initWithFormat:format arguments:args];
    va_end(args);
#ifdef DEBUG
    NSLog(@"[xtream-ios] %@", msg);
#endif
    xtream_log_line(msg.UTF8String);
}

static NSString *FourCCToString(uint32_t fourcc) {
    char buf[5];
    buf[0] = (char)(fourcc & 0xFF);
    buf[1] = (char)((fourcc >> 8) & 0xFF);
    buf[2] = (char)((fourcc >> 16) & 0xFF);
    buf[3] = (char)((fourcc >> 24) & 0xFF);
    buf[4] = '\0';
    for (int i = 0; i < 4; i++) {
        if (buf[i] < 32 || buf[i] > 126) {
            return [NSString stringWithFormat:@"0x%08x", fourcc];
        }
    }
    return [NSString stringWithUTF8String:buf];
}

// Captures high-signal VLC internal messages (warnings, errors, module choices, buffering)
// into debug.log with a per-item cap so the 256 KB log never overflows.
@interface XtreamVLCLogger : NSObject <VLCLogging>
@property (nonatomic, assign) int budget;
@end

@implementation XtreamVLCLogger
@synthesize level = _level;

- (instancetype)init {
    if ((self = [super init])) {
        _level = kVLCLogLevelDebug;
        _budget = 60;
    }
    return self;
}

- (void)handleMessage:(NSString *)message
             logLevel:(VLCLogLevel)level
              context:(nullable VLCLogContext *)context {
    if (message.length == 0) {
        return;
    }
    BOOL keep = NO;
    if (level == kVLCLogLevelError || level == kVLCLogLevelWarning) {
        keep = YES;
    } else {
        static NSArray<NSString *> *markers;
        static dispatch_once_t onceToken;
        dispatch_once(&onceToken, ^{
            markers = @[
                @"using access module",
                @"using stream_filter module",
                @"using demux module",
                @"using video decoder module",
                @"using audio decoder module",
                @"Buffering 0%",
                @"Stream buffering done",
                @"End of video preroll",
                @"late picture",
                @"PCR is called too late",
                @"cannot open",
                @"reconnecting",
                @"HTTP/",
                @"http2",
                @"TLS",
                @"end of stream",
                @"prefetch",
                @"videotoolbox",
            ];
        });
        for (NSString *m in markers) {
            if ([message rangeOfString:m options:NSCaseInsensitiveSearch].location != NSNotFound) {
                keep = YES;
                break;
            }
        }
    }
    if (!keep) {
        return;
    }
    // Skip noisy per-frame or benign warnings.
    if ([message containsString:@"Buffering "] && ![message containsString:@"Buffering 0%"] &&
        ![message containsString:@"Buffering 100%"]) {
        return;
    }
    @synchronized(self) {
        if (_budget <= 0) {
            return;
        }
        _budget--;
    }
    NSString *mod = context.module.length > 0 ? context.module : @"vlc";
    const char *lvl = (level == kVLCLogLevelError) ? "E" : (level == kVLCLogLevelWarning ? "W" : "D");
    XtreamLog(@"[VLC/%s/%@] %@", lvl, mod, message);
}
@end

static void ActivateAudioSession(void) {
    AVAudioSession *session = AVAudioSession.sharedInstance;
    NSError *err = nil;
    if (![session setCategory:AVAudioSessionCategoryPlayback mode:AVAudioSessionModeMoviePlayback options:0 error:&err] && err) {
        XtreamLog(@"AVAudioSession setCategory failed: %@", err.localizedDescription);
    }
    err = nil;
    if (![session setActive:YES error:&err] && err) {
        XtreamLog(@"AVAudioSession setActive(YES) failed: %@", err.localizedDescription);
    }
}

// Loads an artwork image ({"file": cached path, "url": fallback}) and hands it over on the main thread.
static void LoadArtwork(id spec, void (^done)(UIImage *image)) {
    if (![spec isKindOfClass:NSDictionary.class]) {
        return;
    }
    NSString *file = [spec[@"file"] isKindOfClass:NSString.class] ? spec[@"file"] : @"";
    NSString *link = [spec[@"url"] isKindOfClass:NSString.class] ? spec[@"url"] : @"";
    if (file.length > 0 && [NSFileManager.defaultManager fileExistsAtPath:file]) {
        UIImage *image = [UIImage imageWithContentsOfFile:file];
        if (image) {
            done(image);
            return;
        }
    }
    NSURL *url = link.length > 0 ? [NSURL URLWithString:link] : nil;
    if (!url) {
        return;
    }
    [[NSURLSession.sharedSession dataTaskWithURL:url
                               completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
        UIImage *image = data ? [UIImage imageWithData:data] : nil;
        if (image) {
            dispatch_async(dispatch_get_main_queue(), ^{ done(image); });
        }
    }] resume];
}

static NSString *FormatTime(int milliseconds) {
    int total = MAX(milliseconds, 0) / 1000;
    int h = total / 3600, m = (total / 60) % 60, s = total % 60;
    return h > 0 ? [NSString stringWithFormat:@"%d:%02d:%02d", h, m, s]
                 : [NSString stringWithFormat:@"%02d:%02d", m, s];
}

static UIButton *SymbolButton(NSString *symbol, CGFloat pointSize) {
    UIButton *button = [UIButton buttonWithType:UIButtonTypeSystem];
    UIImageSymbolConfiguration *config =
        [UIImageSymbolConfiguration configurationWithPointSize:pointSize weight:UIImageSymbolWeightSemibold];
    [button setImage:[UIImage systemImageNamed:symbol withConfiguration:config] forState:UIControlStateNormal];
    button.tintColor = UIColor.whiteColor;
    button.translatesAutoresizingMaskIntoConstraints = NO;
    return button;
}

static UILabel *TimeLabel(void) {
    UILabel *label = [[UILabel alloc] init];
    label.textColor = UIColor.whiteColor;
    label.font = [UIFont monospacedDigitSystemFontOfSize:13 weight:UIFontWeightMedium];
    label.translatesAutoresizingMaskIntoConstraints = NO;
    return label;
}

// Text with letter spacing and centred (UILabel can't space plain text).
static NSAttributedString *Spaced(NSString *text, UIFont *font, UIColor *color, CGFloat kern) {
    NSMutableParagraphStyle *paragraph = [[NSMutableParagraphStyle alloc] init];
    paragraph.alignment = NSTextAlignmentCenter;
    paragraph.lineBreakMode = NSLineBreakByWordWrapping;
    return [[NSAttributedString alloc] initWithString:text ?: @""
                                           attributes:@{NSFontAttributeName: font,
                                                        NSForegroundColorAttributeName: color,
                                                        NSKernAttributeName: @(kern),
                                                        NSParagraphStyleAttributeName: paragraph}];
}

// A dark radial vignette: clear in the middle, darker toward the corners.
@interface XtreamVignetteView : UIView
@end

@implementation XtreamVignetteView
+ (Class)layerClass {
    return CAGradientLayer.class;
}

- (instancetype)initWithFrame:(CGRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.userInteractionEnabled = NO;
        CAGradientLayer *gradient = (CAGradientLayer *)self.layer;
        gradient.type = kCAGradientLayerRadial;
        gradient.colors = @[(id)UIColor.clearColor.CGColor, (id)UIColor.clearColor.CGColor,
                            (id)[UIColor colorWithWhite:0 alpha:0.72].CGColor];
        gradient.locations = @[@0, @0.35, @1];
        gradient.startPoint = CGPointMake(0.5, 0.5);
        gradient.endPoint = CGPointMake(1, 1);
    }
    return self;
}
@end

@interface XtreamPlayerViewController : UIViewController <VLCMediaPlayerDelegate>
- (void)loadRequest:(NSDictionary *)request;
- (void)closePlayer;
@end

// The player that is on screen, if any. Only touched on the main thread.
static XtreamPlayerViewController *gPlayerRef;

@implementation XtreamPlayerViewController {
    VLCMediaPlayer *_player;
    UIView *_videoView;
    UIView *_controls;
    UILabel *_titleLabel;
    UILabel *_statusLabel;
    UILabel *_elapsedLabel;
    UILabel *_remainingLabel;
    UILabel *_liveLabel;
    UISlider *_slider;
    UIButton *_playButton;
    UIButton *_backButton;
    UIButton *_forwardButton;
    UIButton *_previousButton;
    UIButton *_nextButton;
    // Loading screen (as in Stremio): the blurred backdrop until the first frame (the dimmed
    // picture when playback stalls later), with the logo or title, episode line, loader and status.
    UIImageView *_artworkView;
    UIView *_loadingView;
    UIImageView *_logoView;
    UILabel *_loadingTitle;
    UIView *_backdropGroup;
    UIView *_stallScrim;
    UILabel *_episodeLabel;
    UILabel *_statusText;
    UIView *_loaderRing;
    UIView *_loaderDot;
    BOOL _loadingVisible;
    BOOL _coversShown;
    BOOL _loaded;
    int _lastTime;
    int _stalledTicks;
    id _backdropSpec;
    id _logoSpec;
    NSTimer *_ticker;
    NSTimer *_hideTimer;

    // "Up next" card: shown in the last seconds of an episode, before the next one starts.
    UIView *_upNextCard;
    UIImageView *_upNextThumbView;
    UILabel *_upNextCountLabel;
    UILabel *_upNextTitleLabel;
    NSInteger _upNextThumbIndex;
    int _upNextSeconds;

    NSString *_heading;
    NSArray<NSDictionary *> *_items;
    NSInteger _index;
    BOOL _live;
    BOOL _scrubbing;
    BOOL _controlsVisible;
    BOOL _started;
    BOOL _closing;
    BOOL _wasPlayingBeforeInterruption;
    BOOL _lowMemory;
    CFAbsoluteTime _reportedAt;
    CFAbsoluteTime _itemStartedAt;
    int _lastDisplayed;
    BOOL _firstDataLogged;
    XtreamVLCLogger *_vlcLogger;
    NSURL *_currentURL;
    long long _fileSizeBytes;
    BOOL _tracksLogged;
    BOOL _speedProbeStarted;
    BOOL _bufferingActive;
    int _bufferCount;
    CFAbsoluteTime _bufferStartedAt;
    double _totalBufferSec;
    CFAbsoluteTime _lastStatsAt;
    VLCMediaPlayerState _lastPlayerState;
}

- (void)loadRequest:(NSDictionary *)request {
    _heading = [request[@"title"] isKindOfClass:NSString.class] ? request[@"title"] : @"";
    _items = [request[@"items"] isKindOfClass:NSArray.class] ? request[@"items"] : @[];
    _index = MAX(0, MIN([request[@"start"] integerValue], (NSInteger)_items.count - 1));
    _live = [request[@"live"] boolValue];
    _upNextSeconds = [request[@"up_next"] intValue];
    _backdropSpec = request[@"backdrop"];
    _logoSpec = request[@"logo"];
    if (self.isViewLoaded) {
        [self applyArtwork];
        [self startCurrentItem];
    }
}

#pragma mark - View

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = UIColor.blackColor;

    ActivateAudioSession();
    NSNotificationCenter *nc = NSNotificationCenter.defaultCenter;
    [nc addObserver:self selector:@selector(audioSessionInterrupted:)
               name:AVAudioSessionInterruptionNotification object:AVAudioSession.sharedInstance];
    [nc addObserver:self selector:@selector(audioRouteChanged:)
               name:AVAudioSessionRouteChangeNotification object:AVAudioSession.sharedInstance];
    [nc addObserver:self selector:@selector(mediaServicesReset:)
               name:AVAudioSessionMediaServicesWereResetNotification object:AVAudioSession.sharedInstance];
    [nc addObserver:self selector:@selector(appDidBecomeActive:)
               name:UIApplicationDidBecomeActiveNotification object:nil];

    _videoView = [[UIView alloc] initWithFrame:self.view.bounds];
    _videoView.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    [self.view addSubview:_videoView];
    [_videoView addGestureRecognizer:[[UITapGestureRecognizer alloc] initWithTarget:self action:@selector(toggleControls)]];
    if (@available(iOS 13.4, *)) {
        [_videoView addGestureRecognizer:[[UIHoverGestureRecognizer alloc] initWithTarget:self action:@selector(handleHover:)]];
    }

    unsigned long long totalMB = NSProcessInfo.processInfo.physicalMemory / (1024 * 1024);
    int prefetchKB = totalMB >= 3500 ? 65536 : 32768;
    int readBytes = totalMB >= 3500 ? 1048576 : 524288;
    NSArray<NSString *> *vlcOptions = @[
        @"--avcodec-hw=videotoolbox",
        @"--http-reconnect",
        @"--freetype-font=Avenir Next",
        @"--freetype-bold",
        @"--freetype-color=15921906",
        @"--freetype-outline-thickness=3",
        @"--freetype-shadow-opacity=140",
        @"--freetype-background-opacity=0",
        [NSString stringWithFormat:@"--prefetch-buffer-size=%d", prefetchKB],
        [NSString stringWithFormat:@"--prefetch-read-size=%d", readBytes],
    ];
    _player = [[VLCMediaPlayer alloc] initWithOptions:vlcOptions];
    _vlcLogger = [[XtreamVLCLogger alloc] init];
    _player.libraryInstance.loggers = @[_vlcLogger];
    _player.delegate = self;
    _player.drawable = _videoView;

    [self buildLoadingScreen];
    [self buildControls];
    [self buildUpNextCard];

    _statusLabel = [[UILabel alloc] init];
    _statusLabel.textColor = UIColor.whiteColor;
    _statusLabel.textAlignment = NSTextAlignmentCenter;
    _statusLabel.numberOfLines = 0;
    _statusLabel.translatesAutoresizingMaskIntoConstraints = NO;
    [self.view addSubview:_statusLabel];
    [NSLayoutConstraint activateConstraints:@[
        [_statusLabel.centerXAnchor constraintEqualToAnchor:self.view.centerXAnchor],
        [_statusLabel.centerYAnchor constraintEqualToAnchor:self.view.centerYAnchor constant:60],
        [_statusLabel.widthAnchor constraintLessThanOrEqualToAnchor:self.view.widthAnchor multiplier:0.8],
    ]];

    _controlsVisible = NO;
    _controls.alpha = 0;
    _ticker = [NSTimer scheduledTimerWithTimeInterval:0.5 target:self selector:@selector(tick) userInfo:nil repeats:YES];
    [self applyArtwork];
    [self startCurrentItem];
}

- (void)buildLoadingScreen {
    UIColor *white = UIColor.whiteColor;
    _loadingView = [[UIView alloc] initWithFrame:self.view.bounds];
    _loadingView.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    // Taps go through to the video, which shows the controls (the back button must stay reachable).
    _loadingView.userInteractionEnabled = NO;
    _loadingView.alpha = 0;
    _loadingView.hidden = YES;
    [self.view addSubview:_loadingView];

    // Backdrop, blurred and darkened, stretched 10% past the edges so no blurred edge shows.
    _backdropGroup = [[UIView alloc] initWithFrame:_loadingView.bounds];
    _backdropGroup.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _backdropGroup.backgroundColor = [UIColor colorWithRed:0.043 green:0.043 blue:0.059 alpha:1];
    _backdropGroup.clipsToBounds = YES;
    [_loadingView addSubview:_backdropGroup];
    _artworkView = [[UIImageView alloc] init];
    _artworkView.contentMode = UIViewContentModeScaleAspectFill;
    _artworkView.translatesAutoresizingMaskIntoConstraints = NO;
    [_backdropGroup addSubview:_artworkView];
    [NSLayoutConstraint activateConstraints:@[
        [_artworkView.centerXAnchor constraintEqualToAnchor:_backdropGroup.centerXAnchor],
        [_artworkView.centerYAnchor constraintEqualToAnchor:_backdropGroup.centerYAnchor],
        [_artworkView.widthAnchor constraintEqualToAnchor:_backdropGroup.widthAnchor multiplier:1.1],
        [_artworkView.heightAnchor constraintEqualToAnchor:_backdropGroup.heightAnchor multiplier:1.1],
    ]];
    // Light blur and tint only: the cover has to stay visible behind the title, as in Stremio.
    UIVisualEffectView *blur = [[UIVisualEffectView alloc] initWithEffect:[UIBlurEffect effectWithStyle:UIBlurEffectStyleDark]];
    blur.frame = _backdropGroup.bounds;
    blur.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    blur.alpha = 0.3;
    [_backdropGroup addSubview:blur];
    UIView *darken = [[UIView alloc] initWithFrame:_backdropGroup.bounds];
    darken.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    darken.backgroundColor = [UIColor colorWithWhite:0 alpha:0.15];
    [_backdropGroup addSubview:darken];

    // Over the picture, a stall only dims it.
    _stallScrim = [[UIView alloc] initWithFrame:_loadingView.bounds];
    _stallScrim.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _stallScrim.backgroundColor = [UIColor colorWithWhite:0 alpha:0.52];
    _stallScrim.alpha = 0;
    [_loadingView addSubview:_stallScrim];

    XtreamVignetteView *vignette = [[XtreamVignetteView alloc] initWithFrame:_loadingView.bounds];
    vignette.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    [_loadingView addSubview:vignette];

    // Centrepiece: logo or title, episode line, loader, status.
    _logoView = [[UIImageView alloc] init];
    _logoView.contentMode = UIViewContentModeScaleAspectFit;
    _logoView.translatesAutoresizingMaskIntoConstraints = NO;

    _loadingTitle = [[UILabel alloc] init];
    _loadingTitle.numberOfLines = 3;
    _loadingTitle.adjustsFontSizeToFitWidth = YES;
    _loadingTitle.minimumScaleFactor = 0.6;
    _loadingTitle.translatesAutoresizingMaskIntoConstraints = NO;

    _episodeLabel = [[UILabel alloc] init];
    _episodeLabel.numberOfLines = 2;
    _episodeLabel.hidden = YES;
    _episodeLabel.translatesAutoresizingMaskIntoConstraints = NO;

    UIView *loader = [[UIView alloc] init];
    loader.translatesAutoresizingMaskIntoConstraints = NO;
    _loaderRing = [[UIView alloc] initWithFrame:CGRectMake(12, 12, 40, 40)];
    _loaderRing.layer.cornerRadius = 20;
    _loaderRing.layer.borderWidth = 2;
    _loaderRing.layer.borderColor = [white colorWithAlphaComponent:0.9].CGColor;
    [loader addSubview:_loaderRing];
    _loaderDot = [[UIView alloc] initWithFrame:CGRectMake(26, 26, 12, 12)];
    _loaderDot.layer.cornerRadius = 6;
    _loaderDot.backgroundColor = white;
    [loader addSubview:_loaderDot];

    _statusText = [[UILabel alloc] init];
    _statusText.translatesAutoresizingMaskIntoConstraints = NO;

    UIStackView *stack = [[UIStackView alloc] initWithArrangedSubviews:@[_logoView, _loadingTitle, _episodeLabel, loader, _statusText]];
    stack.axis = UILayoutConstraintAxisVertical;
    stack.alignment = UIStackViewAlignmentCenter;
    stack.spacing = 14;
    stack.translatesAutoresizingMaskIntoConstraints = NO;
    [_loadingView addSubview:stack];

    NSLayoutConstraint *logoWidth = [_logoView.widthAnchor constraintEqualToConstant:360];
    logoWidth.priority = UILayoutPriorityDefaultHigh;
    [NSLayoutConstraint activateConstraints:@[
        [stack.centerXAnchor constraintEqualToAnchor:_loadingView.centerXAnchor],
        [stack.centerYAnchor constraintEqualToAnchor:_loadingView.centerYAnchor],
        [stack.widthAnchor constraintLessThanOrEqualToAnchor:_loadingView.widthAnchor multiplier:0.8],
        [_logoView.heightAnchor constraintEqualToConstant:80],
        logoWidth,
        [_logoView.widthAnchor constraintLessThanOrEqualToAnchor:_loadingView.widthAnchor multiplier:0.8],
        [_loadingTitle.widthAnchor constraintLessThanOrEqualToConstant:900],
        [_episodeLabel.widthAnchor constraintLessThanOrEqualToConstant:900],
        [loader.widthAnchor constraintEqualToConstant:64],
        [loader.heightAnchor constraintEqualToConstant:64],
    ]];
}

// Shows this request's backdrop and logo (loaded from the app's image cache, or downloaded).
- (void)applyArtwork {
    _artworkView.image = nil;
    _logoView.image = nil;
    _logoView.hidden = YES;
    _loadingTitle.hidden = NO;
    _loadingTitle.attributedText = Spaced(_heading, [UIFont systemFontOfSize:32 weight:UIFontWeightBold], UIColor.whiteColor, 1.6);
    __weak XtreamPlayerViewController *weakSelf = self;
    id backdrop = _backdropSpec;
    id logo = _logoSpec;
    LoadArtwork(backdrop, ^(UIImage *image) {
        XtreamPlayerViewController *me = weakSelf;
        if (me && me->_backdropSpec == backdrop) {
            me->_artworkView.image = image;
        }
    });
    LoadArtwork(logo, ^(UIImage *image) {
        XtreamPlayerViewController *me = weakSelf;
        if (me && me->_logoSpec == logo) {
            me->_logoView.image = image;
            me->_logoView.hidden = NO;
            me->_loadingTitle.hidden = YES;
        }
    });
}

// Fades the loading screen in: over the blurred backdrop until the first frame, over the dimmed
// picture when playback stalls later.
- (void)showLoading {
    BOOL covers = !_loaded;
    if (_loadingVisible && _coversShown == covers) {
        return;
    }
    _coversShown = covers;
    _statusText.attributedText = Spaced(covers ? @"Loading stream…" : @"Buffering…",
                                        [UIFont systemFontOfSize:12 weight:UIFontWeightMedium],
                                        [UIColor colorWithWhite:1 alpha:0.55], 0.6);
    UIViewAnimationOptions options = UIViewAnimationOptionBeginFromCurrentState | UIViewAnimationOptionCurveEaseInOut;
    [UIView animateWithDuration:0.3 delay:0 options:options animations:^{
        self->_backdropGroup.alpha = covers ? 1 : 0;
        self->_stallScrim.alpha = covers ? 0 : 1;
    } completion:nil];
    if (_loadingVisible) {
        return;
    }
    _loadingVisible = YES;
    _loadingView.hidden = NO;
    [self startLoaderAnimations];
    [UIView animateWithDuration:0.3 delay:0 options:options animations:^{ self->_loadingView.alpha = 1; } completion:nil];
}

- (void)hideLoading {
    if (!_loadingVisible) {
        return;
    }
    _loadingVisible = NO;
    UIViewAnimationOptions options = UIViewAnimationOptionBeginFromCurrentState | UIViewAnimationOptionCurveEaseInOut;
    [UIView animateWithDuration:0.3 delay:0 options:options animations:^{ self->_loadingView.alpha = 0; } completion:^(BOOL finished) {
        if (!self->_loadingVisible) {
            self->_loadingView.hidden = YES;
            [self stopLoaderAnimations];
        }
    }];
}

// The title (or logo) flashes, the ring grows and fades around the dot, like Stremio's loader.
- (void)startLoaderAnimations {
    CABasicAnimation *(^pulse)(float, float, CFTimeInterval) = ^CABasicAnimation *(float from, float to, CFTimeInterval duration) {
        CABasicAnimation *a = [CABasicAnimation animationWithKeyPath:@"opacity"];
        a.fromValue = @(from);
        a.toValue = @(to);
        a.duration = duration;
        a.autoreverses = YES;
        a.repeatCount = HUGE_VALF;
        a.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseInEaseOut];
        return a;
    };
    // The title and logo breathe: scale 1 to 1.05, opacity 0.75 to 1, a soft glow at the peak.
    for (CALayer *layer in @[_logoView.layer, _loadingTitle.layer]) {
        CABasicAnimation *scale = [CABasicAnimation animationWithKeyPath:@"transform.scale"];
        scale.fromValue = @1.0;
        scale.toValue = @1.05;
        CABasicAnimation *opacity = [CABasicAnimation animationWithKeyPath:@"opacity"];
        opacity.fromValue = @0.75;
        opacity.toValue = @1.0;
        CABasicAnimation *glow = [CABasicAnimation animationWithKeyPath:@"shadowOpacity"];
        glow.fromValue = @0.0;
        glow.toValue = @0.8;
        CAAnimationGroup *breathe = [CAAnimationGroup animation];
        breathe.animations = @[scale, opacity, glow];
        breathe.duration = 2.5;
        breathe.autoreverses = YES;
        breathe.repeatCount = HUGE_VALF;
        breathe.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseInEaseOut];
        layer.shadowColor = UIColor.whiteColor.CGColor;
        layer.shadowRadius = 12;
        layer.shadowOffset = CGSizeZero;
        layer.shadowOpacity = 0;
        [layer addAnimation:breathe forKey:@"breathe"];
    }
    [_loaderDot.layer addAnimation:pulse(1, 0.55, 0.7) forKey:@"flash"];

    CABasicAnimation *grow = [CABasicAnimation animationWithKeyPath:@"transform.scale"];
    grow.fromValue = @0.55;
    grow.toValue = @1.5;
    CABasicAnimation *fade = [CABasicAnimation animationWithKeyPath:@"opacity"];
    fade.fromValue = @0.9;
    fade.toValue = @0;
    CAAnimationGroup *ring = [CAAnimationGroup animation];
    ring.animations = @[grow, fade];
    ring.duration = 1.4;
    ring.repeatCount = HUGE_VALF;
    ring.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseOut];
    [_loaderRing.layer addAnimation:ring forKey:@"ring"];
}

- (void)stopLoaderAnimations {
    [_logoView.layer removeAllAnimations];
    [_loadingTitle.layer removeAllAnimations];
    _logoView.layer.shadowOpacity = 0;
    _loadingTitle.layer.shadowOpacity = 0;
    [_loaderDot.layer removeAllAnimations];
    [_loaderRing.layer removeAllAnimations];
}

// The first frame is on screen; the loading screen fades out (see tick).
- (void)markLoaded {
    _loaded = YES;
}

- (void)buildUpNextCard {
    _upNextThumbIndex = -1;
    _upNextCard = [[UIView alloc] init];
    _upNextCard.backgroundColor = [UIColor colorWithWhite:0 alpha:0.85];
    _upNextCard.layer.cornerRadius = 12;
    _upNextCard.layer.borderWidth = 1;
    _upNextCard.layer.borderColor = [UIColor colorWithWhite:1 alpha:0.15].CGColor;
    _upNextCard.hidden = YES;
    _upNextCard.translatesAutoresizingMaskIntoConstraints = NO;
    [self.view addSubview:_upNextCard];

    _upNextThumbView = [[UIImageView alloc] init];
    _upNextThumbView.contentMode = UIViewContentModeScaleAspectFill;
    _upNextThumbView.clipsToBounds = YES;
    _upNextThumbView.layer.cornerRadius = 6;
    _upNextThumbView.backgroundColor = [UIColor colorWithWhite:1 alpha:0.08];
    _upNextThumbView.hidden = YES;
    _upNextThumbView.translatesAutoresizingMaskIntoConstraints = NO;

    _upNextCountLabel = [[UILabel alloc] init];
    _upNextCountLabel.font = [UIFont systemFontOfSize:12 weight:UIFontWeightMedium];
    _upNextCountLabel.textColor = [UIColor colorWithWhite:1 alpha:0.65];

    _upNextTitleLabel = [[UILabel alloc] init];
    _upNextTitleLabel.font = [UIFont systemFontOfSize:16 weight:UIFontWeightBold];
    _upNextTitleLabel.textColor = UIColor.whiteColor;
    _upNextTitleLabel.lineBreakMode = NSLineBreakByTruncatingTail;

    UIButton *playNow = [UIButton buttonWithType:UIButtonTypeSystem];
    [playNow setTitle:@"Play now" forState:UIControlStateNormal];
    [playNow setTitleColor:UIColor.blackColor forState:UIControlStateNormal];
    playNow.titleLabel.font = [UIFont systemFontOfSize:13 weight:UIFontWeightBold];
    playNow.backgroundColor = UIColor.whiteColor;
    playNow.layer.cornerRadius = 13;
    playNow.contentEdgeInsets = UIEdgeInsetsMake(4, 14, 4, 14);
    [playNow addTarget:self action:@selector(nextItem) forControlEvents:UIControlEventTouchUpInside];

    UIStackView *textStack = [[UIStackView alloc] initWithArrangedSubviews:@[_upNextCountLabel, _upNextTitleLabel, playNow]];
    textStack.axis = UILayoutConstraintAxisVertical;
    textStack.alignment = UIStackViewAlignmentLeading;
    textStack.spacing = 4;

    UIStackView *row = [[UIStackView alloc] initWithArrangedSubviews:@[_upNextThumbView, textStack]];
    row.axis = UILayoutConstraintAxisHorizontal;
    row.alignment = UIStackViewAlignmentCenter;
    row.spacing = 12;
    row.translatesAutoresizingMaskIntoConstraints = NO;
    [_upNextCard addSubview:row];

    [NSLayoutConstraint activateConstraints:@[
        [_upNextCard.trailingAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.trailingAnchor constant:-24],
        [_upNextCard.bottomAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.bottomAnchor constant:-120],
        [_upNextCard.widthAnchor constraintEqualToConstant:360],
        [_upNextThumbView.widthAnchor constraintEqualToConstant:104],
        [_upNextThumbView.heightAnchor constraintEqualToConstant:58],
        [row.leadingAnchor constraintEqualToAnchor:_upNextCard.leadingAnchor constant:14],
        [row.trailingAnchor constraintEqualToAnchor:_upNextCard.trailingAnchor constant:-14],
        [row.topAnchor constraintEqualToAnchor:_upNextCard.topAnchor constant:12],
        [row.bottomAnchor constraintEqualToAnchor:_upNextCard.bottomAnchor constant:-12],
    ]];
}

// Shows the "up next" card with the countdown and next episode thumbnail, or hides it.
- (void)setUpNextRemaining:(double)remaining {
    if (remaining <= 0 || _index + 1 >= (NSInteger)_items.count) {
        _upNextCard.hidden = YES;
        return;
    }
    NSInteger nextIndex = _index + 1;
    NSDictionary *next = _items[nextIndex];
    NSString *subtitle = [next[@"subtitle"] isKindOfClass:NSString.class] ? next[@"subtitle"] : @"";
    NSString *title = subtitle.length > 0 ? subtitle : ([next[@"title"] isKindOfClass:NSString.class] ? next[@"title"] : @"");
    _upNextTitleLabel.text = title.length > 0 ? title : @"Next episode";
    _upNextCountLabel.text = [NSString stringWithFormat:@"Up next in %d s", (int)ceil(remaining)];
    if (_upNextThumbIndex != nextIndex) {
        _upNextThumbIndex = nextIndex;
        _upNextThumbView.image = nil;
        _upNextThumbView.hidden = YES;
        __weak typeof(self) weakSelf = self;
        LoadArtwork(next[@"thumbnail"], ^(UIImage *image) {
            XtreamPlayerViewController *me = weakSelf;
            if (me && me->_upNextThumbIndex == nextIndex) {
                me->_upNextThumbView.image = image;
                me->_upNextThumbView.hidden = NO;
            }
        });
    }
    _upNextCard.hidden = NO;
}

- (void)buildControls {
    _controls = [[UIView alloc] init];
    _controls.translatesAutoresizingMaskIntoConstraints = NO;
    [self.view addSubview:_controls];
    [NSLayoutConstraint activateConstraints:@[
        [_controls.leadingAnchor constraintEqualToAnchor:self.view.leadingAnchor],
        [_controls.trailingAnchor constraintEqualToAnchor:self.view.trailingAnchor],
        [_controls.topAnchor constraintEqualToAnchor:self.view.topAnchor],
        [_controls.bottomAnchor constraintEqualToAnchor:self.view.bottomAnchor],
    ]];

    UIColor *scrim = [UIColor colorWithWhite:0 alpha:0.55];
    UIView *topBar = [[UIView alloc] init];
    topBar.backgroundColor = scrim;
    topBar.translatesAutoresizingMaskIntoConstraints = NO;
    UIView *bottomBar = [[UIView alloc] init];
    bottomBar.backgroundColor = scrim;
    bottomBar.translatesAutoresizingMaskIntoConstraints = NO;
    [_controls addSubview:topBar];
    [_controls addSubview:bottomBar];

    UILayoutGuide *safe = _controls.safeAreaLayoutGuide;

    // Top bar: close button and title.
    UIButton *close = SymbolButton(@"xmark", 20);
    [close addTarget:self action:@selector(closePlayer) forControlEvents:UIControlEventTouchUpInside];
    _titleLabel = [[UILabel alloc] init];
    _titleLabel.textColor = UIColor.whiteColor;
    _titleLabel.font = [UIFont systemFontOfSize:17 weight:UIFontWeightSemibold];
    _titleLabel.translatesAutoresizingMaskIntoConstraints = NO;
    UIButton *tracks = SymbolButton(@"captions.bubble", 22);
    tracks.showsMenuAsPrimaryAction = YES;
    __weak XtreamPlayerViewController *weakSelf = self;
    tracks.menu = [UIMenu menuWithChildren:@[
        [UIDeferredMenuElement elementWithUncachedProvider:^(void (^completion)(NSArray<UIMenuElement *> *)) {
            completion([weakSelf trackMenuElements]);
        }],
    ]];
    [topBar addSubview:close];
    [topBar addSubview:_titleLabel];
    [topBar addSubview:tracks];
    [NSLayoutConstraint activateConstraints:@[
        [topBar.leadingAnchor constraintEqualToAnchor:_controls.leadingAnchor],
        [topBar.trailingAnchor constraintEqualToAnchor:_controls.trailingAnchor],
        [topBar.topAnchor constraintEqualToAnchor:_controls.topAnchor],
        [topBar.bottomAnchor constraintEqualToAnchor:safe.topAnchor constant:52],
        [close.leadingAnchor constraintEqualToAnchor:safe.leadingAnchor constant:8],
        [close.bottomAnchor constraintEqualToAnchor:topBar.bottomAnchor constant:-4],
        [close.widthAnchor constraintEqualToConstant:44],
        [close.heightAnchor constraintEqualToConstant:44],
        [_titleLabel.leadingAnchor constraintEqualToAnchor:close.trailingAnchor constant:4],
        [_titleLabel.trailingAnchor constraintEqualToAnchor:tracks.leadingAnchor constant:-8],
        [_titleLabel.centerYAnchor constraintEqualToAnchor:close.centerYAnchor],
        [tracks.trailingAnchor constraintEqualToAnchor:safe.trailingAnchor constant:-8],
        [tracks.centerYAnchor constraintEqualToAnchor:close.centerYAnchor],
        [tracks.widthAnchor constraintEqualToConstant:44],
        [tracks.heightAnchor constraintEqualToConstant:44],
    ]];

    // Bottom bar: seek slider with times, then the transport buttons.
    _elapsedLabel = TimeLabel();
    _remainingLabel = TimeLabel();
    _remainingLabel.textAlignment = NSTextAlignmentRight;
    _liveLabel = TimeLabel();
    _liveLabel.text = @"LIVE";
    _liveLabel.textColor = [UIColor colorWithRed:1 green:0.35 blue:0.45 alpha:1];
    _liveLabel.hidden = YES;
    _slider = [[UISlider alloc] init];
    _slider.translatesAutoresizingMaskIntoConstraints = NO;
    _slider.tintColor = [UIColor colorWithRed:0.55 green:0.4 blue:0.98 alpha:1];
    [_slider addTarget:self action:@selector(scrubBegan) forControlEvents:UIControlEventTouchDown];
    [_slider addTarget:self action:@selector(scrubMoved) forControlEvents:UIControlEventValueChanged];
    [_slider addTarget:self action:@selector(scrubEnded)
        forControlEvents:UIControlEventTouchUpInside | UIControlEventTouchUpOutside | UIControlEventTouchCancel];

    _previousButton = SymbolButton(@"backward.end.fill", 22);
    _backButton = SymbolButton(@"gobackward.10", 28);
    _playButton = SymbolButton(@"pause.fill", 38);
    _forwardButton = SymbolButton(@"goforward.10", 28);
    _nextButton = SymbolButton(@"forward.end.fill", 22);
    [_previousButton addTarget:self action:@selector(previousItem) forControlEvents:UIControlEventTouchUpInside];
    [_backButton addTarget:self action:@selector(jumpBack) forControlEvents:UIControlEventTouchUpInside];
    [_playButton addTarget:self action:@selector(togglePlay) forControlEvents:UIControlEventTouchUpInside];
    [_forwardButton addTarget:self action:@selector(jumpForward) forControlEvents:UIControlEventTouchUpInside];
    [_nextButton addTarget:self action:@selector(nextItem) forControlEvents:UIControlEventTouchUpInside];

    UIStackView *transport = [[UIStackView alloc] initWithArrangedSubviews:@[
        _previousButton, _backButton, _playButton, _forwardButton, _nextButton ]];
    transport.axis = UILayoutConstraintAxisHorizontal;
    transport.alignment = UIStackViewAlignmentCenter;
    transport.distribution = UIStackViewDistributionEqualSpacing;
    transport.spacing = 24;
    transport.translatesAutoresizingMaskIntoConstraints = NO;

    [bottomBar addSubview:_slider];
    [bottomBar addSubview:_elapsedLabel];
    [bottomBar addSubview:_remainingLabel];
    [bottomBar addSubview:_liveLabel];
    [bottomBar addSubview:transport];
    [NSLayoutConstraint activateConstraints:@[
        [bottomBar.leadingAnchor constraintEqualToAnchor:_controls.leadingAnchor],
        [bottomBar.trailingAnchor constraintEqualToAnchor:_controls.trailingAnchor],
        [bottomBar.bottomAnchor constraintEqualToAnchor:_controls.bottomAnchor],
        [bottomBar.topAnchor constraintEqualToAnchor:transport.topAnchor constant:-86],
        [_slider.leadingAnchor constraintEqualToAnchor:safe.leadingAnchor constant:20],
        [_slider.trailingAnchor constraintEqualToAnchor:safe.trailingAnchor constant:-20],
        [_slider.topAnchor constraintEqualToAnchor:bottomBar.topAnchor constant:14],
        [_elapsedLabel.leadingAnchor constraintEqualToAnchor:_slider.leadingAnchor],
        [_elapsedLabel.topAnchor constraintEqualToAnchor:_slider.bottomAnchor constant:6],
        [_remainingLabel.trailingAnchor constraintEqualToAnchor:_slider.trailingAnchor],
        [_remainingLabel.topAnchor constraintEqualToAnchor:_slider.bottomAnchor constant:6],
        [_liveLabel.leadingAnchor constraintEqualToAnchor:_slider.leadingAnchor],
        [_liveLabel.topAnchor constraintEqualToAnchor:_slider.bottomAnchor constant:6],
        [transport.centerXAnchor constraintEqualToAnchor:safe.centerXAnchor],
        [transport.bottomAnchor constraintEqualToAnchor:safe.bottomAnchor constant:-12],
        [transport.widthAnchor constraintLessThanOrEqualToConstant:420],
        [transport.leadingAnchor constraintGreaterThanOrEqualToAnchor:safe.leadingAnchor constant:20],
        [transport.trailingAnchor constraintLessThanOrEqualToAnchor:safe.trailingAnchor constant:-20],
    ]];
    // Fill the width on narrow screens, but stay compact on wide ones.
    NSLayoutConstraint *fill = [transport.widthAnchor constraintEqualToConstant:420];
    fill.priority = UILayoutPriorityDefaultHigh;
    fill.active = YES;
}

#pragma mark - Playback

- (void)startCurrentItem {
    if (_items.count == 0) {
        return;
    }
    NSDictionary *item = _items[_index];
    // Downloaded episodes arrive as plain file paths, streams as http(s) URLs.
    NSString *address = item[@"url"];
    NSURL *url = [address hasPrefix:@"/"] ? [NSURL fileURLWithPath:address] : [NSURL URLWithString:address];
    if (url.isFileURL && ![NSFileManager.defaultManager fileExistsAtPath:url.path]) {
        _statusLabel.text = @"This download is missing from the device.";
        return;
    }
    if (!url) {
        _statusLabel.text = @"This stream has an invalid address.";
        return;
    }
    _statusLabel.text = @"";
    _titleLabel.text = _items.count > 1 && [item[@"title"] length] > 0 ? item[@"title"] : _heading;
    NSString *episode = [item[@"subtitle"] isKindOfClass:NSString.class] ? item[@"subtitle"] : @"";
    _episodeLabel.attributedText = Spaced(episode, [UIFont systemFontOfSize:17 weight:UIFontWeightMedium],
                                          [UIColor colorWithWhite:1 alpha:0.65], 0);
    _episodeLabel.hidden = episode.length == 0;
    VLCMedia *media = [VLCMedia mediaWithURL:url];
    // Keep network-caching short so playback starts right away; the 32-64 MiB prefetch ring buffer
    // configured on VLCMediaPlayer reads ahead in the background without delaying the first frame.
    unsigned long long totalMB = NSProcessInfo.processInfo.physicalMemory / (1024 * 1024);
    size_t availMB = os_proc_available_memory() / (1024 * 1024);
    BOOL tight = _lowMemory || (availMB > 0 && availMB < 250);
    int cachingMs = _live ? (tight ? 2000 : 3000) : (tight ? 1000 : 1500);
    XtreamLog(@"Starting %@ item (caching=%dms, prefetch=%dMB, ram=%lluMB, avail=%zuMB)",
              _live ? @"live" : @"vod", cachingMs, totalMB >= 3500 ? 64 : 32, totalMB, availMB);
    [media addOptions:@{@"network-caching": @(cachingMs)}];
    NSDictionary *headers = item[@"headers"];
    if ([headers isKindOfClass:NSDictionary.class]) {
        for (NSString *key in headers) {
            NSString *val = [headers[key] isKindOfClass:NSString.class] ? headers[key] : nil;
            if (val.length == 0) continue;
            NSString *lower = key.lowercaseString;
            if ([lower isEqualToString:@"user-agent"]) {
                [media addOptions:@{@"http-user-agent": val}];
            } else if ([lower isEqualToString:@"referer"] || [lower isEqualToString:@"referrer"]) {
                [media addOptions:@{@"http-referrer": val}];
            }
        }
    }
    double resume = [item[@"resume"] doubleValue];
    if (!_live && resume > 0) {
        [media addOptions:@{@"start-time": @(resume)}];
    }
    _reportedAt = CFAbsoluteTimeGetCurrent();
    _itemStartedAt = _reportedAt;
    _lastStatsAt = _reportedAt;
    _currentURL = url;
    _fileSizeBytes = -1;
    _tracksLogged = NO;
    _speedProbeStarted = NO;
    _bufferingActive = NO;
    _bufferCount = 0;
    _bufferStartedAt = 0;
    _totalBufferSec = 0;
    _lastPlayerState = VLCMediaPlayerStateStopped;
    @synchronized(_vlcLogger) {
        _vlcLogger.budget = 60;
    }
    if (!url.isFileURL) {
        [self probeHeadForURL:url];
    }
    _player.media = media;
    [_player play];
    _started = YES;
    [UIApplication.sharedApplication setIdleTimerDisabled:YES];
    _loaded = NO;
    _firstDataLogged = NO;
    _lastTime = 0;
    _lastDisplayed = 0;
    _stalledTicks = 0;
    _upNextThumbIndex = -1;
    _upNextCard.hidden = YES;
    if (!_live) {
        // Mark this episode watched immediately (including when auto-advancing to the next one).
        xtream_native_progress((long)_index, 0, 0, 0);
    }
    [self showLoading];
    [self refreshButtons];
}

// Lightweight HEAD request to learn file size, redirect host, range support, and server RTT.
- (void)probeHeadForURL:(NSURL *)url {
    NSMutableURLRequest *req = [NSMutableURLRequest requestWithURL:url
                                                       cachePolicy:NSURLRequestReloadIgnoringLocalCacheData
                                                   timeoutInterval:6.0];
    req.HTTPMethod = @"HEAD";
    CFAbsoluteTime t0 = CFAbsoluteTimeGetCurrent();
    __weak typeof(self) weakSelf = self;
    [[NSURLSession.sharedSession dataTaskWithRequest:req
                                   completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
        double ms = (CFAbsoluteTimeGetCurrent() - t0) * 1000.0;
        if (error) {
            XtreamLog(@"Probe HEAD failed in %.0fms: %@", ms, error.localizedDescription);
            return;
        }
        NSHTTPURLResponse *http = [response isKindOfClass:NSHTTPURLResponse.class] ? (NSHTTPURLResponse *)response : nil;
        long long len = http ? http.expectedContentLength : -1;
        NSString *host = response.URL.host ?: @"?";
        NSString *ranges = http.allHeaderFields[@"Accept-Ranges"] ?: http.allHeaderFields[@"accept-ranges"] ?: @"?";
        NSString *ctype = http.MIMEType ?: @"?";
        XtreamLog(@"Probe HEAD: status=%ld host=%@ size=%.1fMB ranges=%@ type=%@ in %.0fms",
                  (long)(http ? http.statusCode : 0), host, len > 0 ? len / (1024.0 * 1024.0) : -1.0, ranges, ctype, ms);
        if (len > 0) {
            dispatch_async(dispatch_get_main_queue(), ^{
                XtreamPlayerViewController *strong = weakSelf;
                if (strong && [strong->_currentURL isEqual:url]) {
                    strong->_fileSizeBytes = len;
                }
            });
        }
    }] resume];
}

// Measures raw CDN download speed using iOS NSURLSession (2 MB range GET) when a stall happens,
// so we can compare native iOS throughput against VLC's HTTP reader.
- (void)probeSpeedForURL:(NSURL *)url {
    if (!url || url.isFileURL || _speedProbeStarted) {
        return;
    }
    _speedProbeStarted = YES;
    NSMutableURLRequest *req = [NSMutableURLRequest requestWithURL:url
                                                       cachePolicy:NSURLRequestReloadIgnoringLocalCacheData
                                                   timeoutInterval:12.0];
    req.HTTPMethod = @"GET";
    [req setValue:@"bytes=0-2097151" forHTTPHeaderField:@"Range"];
    CFAbsoluteTime t0 = CFAbsoluteTimeGetCurrent();
    [[NSURLSession.sharedSession dataTaskWithRequest:req
                                   completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
        double sec = CFAbsoluteTimeGetCurrent() - t0;
        if (error) {
            XtreamLog(@"Probe 2MB URLSession failed in %.2fs: %@", sec, error.localizedDescription);
            return;
        }
        NSHTTPURLResponse *http = [response isKindOfClass:NSHTTPURLResponse.class] ? (NSHTTPURLResponse *)response : nil;
        double mb = data.length / (1024.0 * 1024.0);
        double mbps = sec > 0.001 ? (data.length * 8.0 / 1000000.0) / sec : 0.0;
        XtreamLog(@"Probe 2MB URLSession: %.1fMbps (%.2fMB in %.2fs, status=%ld, host=%@)",
                  mbps, mb, sec, (long)(http ? http.statusCode : 0), response.URL.host ?: @"?");
    }] resume];
}

- (void)logTracksIfReady:(int)lengthMs {
    if (_tracksLogged) {
        return;
    }
    NSArray *tracks = _player.media.tracksInformation;
    if (tracks.count == 0) {
        return;
    }
    _tracksLogged = YES;
    NSMutableArray<NSString *> *parts = [NSMutableArray array];
    for (NSDictionary *t in tracks) {
        if (![t isKindOfClass:NSDictionary.class]) {
            continue;
        }
        NSString *type = t[VLCMediaTracksInformationType];
        uint32_t fourcc = [t[VLCMediaTracksInformationCodec] unsignedIntValue];
        NSString *codec = FourCCToString(fourcc);
        int bitrate = [t[VLCMediaTracksInformationBitrate] intValue];
        if ([type isEqualToString:VLCMediaTracksInformationTypeVideo]) {
            int w = [t[VLCMediaTracksInformationVideoWidth] intValue];
            int h = [t[VLCMediaTracksInformationVideoHeight] intValue];
            int fn = [t[VLCMediaTracksInformationFrameRate] intValue];
            int fd = [t[VLCMediaTracksInformationFrameRateDenominator] intValue];
            double fps = (fd > 0) ? ((double)fn / (double)fd) : 0.0;
            [parts addObject:[NSString stringWithFormat:@"V:%@ %dx%d %.2ffps %.1fMbps",
                              codec, w, h, fps, bitrate / 1000000.0]];
        } else if ([type isEqualToString:VLCMediaTracksInformationTypeAudio]) {
            int ch = [t[VLCMediaTracksInformationAudioChannelsNumber] intValue];
            int rate = [t[VLCMediaTracksInformationAudioRate] intValue];
            [parts addObject:[NSString stringWithFormat:@"A:%@ %dch %dHz %.0fkbps",
                              codec, ch, rate, bitrate / 1000.0]];
        }
    }
    double fileMbps = (_fileSizeBytes > 0 && lengthMs > 0)
        ? ((double)_fileSizeBytes * 8.0 / ((double)lengthMs / 1000.0) / 1000000.0)
        : 0.0;
    XtreamLog(@"Tracks: [%@] dur=%@ file=%.1fMB avgBitrate=%.1fMbps",
              [parts componentsJoinedByString:@", "], FormatTime(lengthMs),
              _fileSizeBytes > 0 ? _fileSizeBytes / (1024.0 * 1024.0) : -1.0, fileMbps);
}

// Tells Rust where playback is, so it can resume there later (on any device).
- (void)reportProgress:(BOOL)closed {
    _reportedAt = CFAbsoluteTimeGetCurrent();
    int length = _player.media.length.intValue;
    int time = _player.time.intValue;
    if (_live || _items.count == 0 || length <= 0) {
        if (closed) {
            xtream_native_progress((long)_index, 0, 0, 1);
        }
        return;
    }
    xtream_native_progress((long)_index, time / 1000.0, length / 1000.0, closed ? 1 : 0);
}

- (void)nextItem {
    [self reportProgress:NO];
    if (_index + 1 < (NSInteger)_items.count) {
        _index += 1;
        [self startCurrentItem];
    }
}

- (void)previousItem {
    [self reportProgress:NO];
    if (_index > 0) {
        _index -= 1;
        [self startCurrentItem];
    }
}

- (void)togglePlay {
    if (_player.isPlaying) {
        [_player pause];
    } else {
        ActivateAudioSession();
        _player.audio.muted = NO;
        [_player play];
    }
    [self tick];
    [self showControls];
}

- (void)restoreAudioAndResume:(BOOL)resume {
    if (_closing || !_player) {
        return;
    }
    ActivateAudioSession();
    _player.audio.muted = NO;
    if (_player.audio.volume <= 0) {
        _player.audio.volume = 100;
    }
    if (!resume) {
        return;
    }
    int beforeMs = _player.time.intValue;
    int beforeDisp = _player.media.statistics.displayedPictures;
    NSInteger beforeIndex = _index;
    if (!_player.isPlaying) {
        [_player play];
    }
    // VLCKit's audiounit_ios / VideoToolbox clock can stay wedged after a phone or FaceTime
    // call even after [_player play]. If neither timestamp nor displayed frames advance within
    // 1.5s, cleanly reopen the current item at its last position.
    __weak typeof(self) weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(1.5 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
        XtreamPlayerViewController *me = weakSelf;
        if (!me || me->_closing || !me->_player || me->_index != beforeIndex) {
            return;
        }
        int nowMs = me->_player.time.intValue;
        int nowDisp = me->_player.media.statistics.displayedPictures;
        if (nowMs == beforeMs && nowDisp == beforeDisp) {
            double resumeSec = (!me->_live && beforeMs > 0) ? (beforeMs / 1000.0) : 0.0;
            XtreamLog(@"Playback wedged after audio interruption at %.1fs; reopening stream", resumeSec);
            if (!me->_live && resumeSec > 0 && me->_index >= 0 && me->_index < (NSInteger)me->_items.count) {
                NSMutableArray<NSDictionary *> *updated = [me->_items mutableCopy];
                NSMutableDictionary *item = [updated[me->_index] mutableCopy];
                item[@"resume"] = @(resumeSec);
                updated[me->_index] = item;
                me->_items = updated;
            }
            [me->_player stop];
            ActivateAudioSession();
            [me startCurrentItem];
        }
    });
}

- (void)audioSessionInterrupted:(NSNotification *)notification {
    NSDictionary *info = notification.userInfo;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (self->_closing || !self->_player) {
            return;
        }
        NSUInteger type = [info[AVAudioSessionInterruptionTypeKey] unsignedIntegerValue];
        if (type == AVAudioSessionInterruptionTypeBegan) {
            self->_wasPlayingBeforeInterruption = self->_player.isPlaying;
            XtreamLog(@"Audio interruption began (wasPlaying=%d)", self->_wasPlayingBeforeInterruption);
            if (self->_wasPlayingBeforeInterruption) {
                [self->_player pause];
            }
        } else if (type == AVAudioSessionInterruptionTypeEnded) {
            NSUInteger options = [info[AVAudioSessionInterruptionOptionKey] unsignedIntegerValue];
            BOOL shouldResume = (options & AVAudioSessionInterruptionOptionShouldResume) != 0;
            XtreamLog(@"Audio interruption ended (shouldResume=%d, wasPlaying=%d)",
                      shouldResume, self->_wasPlayingBeforeInterruption);
            BOOL resume = shouldResume || self->_wasPlayingBeforeInterruption;
            self->_wasPlayingBeforeInterruption = NO;
            [self restoreAudioAndResume:resume];
        }
    });
}

- (void)audioRouteChanged:(NSNotification *)notification {
    NSDictionary *info = notification.userInfo;
    dispatch_async(dispatch_get_main_queue(), ^{
        NSUInteger reason = [info[AVAudioSessionRouteChangeReasonKey] unsignedIntegerValue];
        XtreamLog(@"Audio route changed (reason=%lu)", (unsigned long)reason);
        if (reason == AVAudioSessionRouteChangeReasonOldDeviceUnavailable && self->_player.isPlaying) {
            [self->_player pause];
        }
    });
}

- (void)mediaServicesReset:(NSNotification *)notification {
    dispatch_async(dispatch_get_main_queue(), ^{
        XtreamLog(@"AVAudioSession media services were reset");
        [self restoreAudioAndResume:self->_player.isPlaying || self->_wasPlayingBeforeInterruption];
    });
}

- (void)appDidBecomeActive:(NSNotification *)notification {
    if (_closing || !_player) {
        return;
    }
    if (_wasPlayingBeforeInterruption) {
        _wasPlayingBeforeInterruption = NO;
        [self restoreAudioAndResume:YES];
    } else {
        ActivateAudioSession();
        _player.audio.muted = NO;
    }
}

- (void)didReceiveMemoryWarning {
    [super didReceiveMemoryWarning];
    _lowMemory = YES;
    XtreamLog(@"Memory warning received (avail=%zuMB); next stream will use smaller buffer",
              os_proc_available_memory() / (1024 * 1024));
}

- (void)dealloc {
    [NSNotificationCenter.defaultCenter removeObserver:self];
}

- (void)jumpBack {
    [_player jumpBackward:10];
    [self showControls];
}

- (void)jumpForward {
    [_player jumpForward:10];
    [self showControls];
}

- (void)closePlayer {
    if (_closing) {
        return;
    }
    _closing = YES;
    XtreamLog(@"Closing player (index=%ld, live=%d)", (long)_index, _live);
    if (gPlayerRef == self) {
        gPlayerRef = nil;
    }
    [NSNotificationCenter.defaultCenter removeObserver:self];
    [_ticker invalidate];
    [_hideTimer invalidate];
    _ticker = nil;
    _hideTimer = nil;
    [self stopLoaderAnimations];

    int length = _player.media.length.intValue;
    int time = _player.time.intValue;
    if (_bufferingActive && _bufferStartedAt > 0) {
        _totalBufferSec += CFAbsoluteTimeGetCurrent() - _bufferStartedAt;
        _bufferingActive = NO;
    }
    VLCMediaStats endStats = _player.media.statistics;
    double wallSec = _itemStartedAt > 0 ? (CFAbsoluteTimeGetCurrent() - _itemStartedAt) : 0.0;
    double avgInMbps = wallSec > 0.5 ? ((double)endStats.readBytes * 8.0 / 1000000.0) / wallSec : 0.0;
    double fileMbps = (_fileSizeBytes > 0 && length > 0)
        ? ((double)_fileSizeBytes * 8.0 / ((double)length / 1000.0) / 1000000.0) : 0.0;
    XtreamLog(@"Summary: wall=%.1fs pos=%@/%@ bufs=%d totalBuf=%.1fs avgIn=%.1fMbps fileBitrate=%.1fMbps read=%.1fMB demuxRead=%.1fMB disp=%d lost=%d",
              wallSec, FormatTime(time), FormatTime(length), _bufferCount, _totalBufferSec, avgInMbps, fileMbps,
              endStats.readBytes / (1024.0 * 1024.0), endStats.demuxReadBytes / (1024.0 * 1024.0),
              endStats.displayedPictures, endStats.lostPictures);
    long idx = (long)_index;
    BOOL shouldReportTime = !_live && _items.count > 0 && length > 0;

    VLCMediaPlayer *player = _player;
    _player = nil;
    player.delegate = nil;
    player.libraryInstance.loggers = nil;
    // Pause and detach the drawable on the main thread before stopping on a background queue, so
    // VLCKit's video output teardown cannot race with UIKit dismissal or deadlock the main thread.
    [player pause];
    player.drawable = nil;
    [UIApplication.sharedApplication setIdleTimerDisabled:NO];

    UIViewController *presenting = self.presentingViewController;
    void (^finish)(void) = ^{
        if (presenting) {
            [presenting.view.window makeKeyAndVisible];
            [presenting.view setNeedsLayout];
            [presenting.view setNeedsDisplay];
        }
        if (shouldReportTime) {
            xtream_native_progress(idx, time / 1000.0, length / 1000.0, 1);
        } else {
            xtream_native_progress(idx, 0, 0, 1);
        }
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            [player stop];
        });
    };
    if (presenting) {
        [self dismissViewControllerAnimated:YES completion:finish];
    } else {
        finish();
    }
}

- (void)viewDidDisappear:(BOOL)animated {
    [super viewDidDisappear:animated];
    if (self.isBeingDismissed || self.presentingViewController == nil) {
        gPlayerRef = nil;
    }
}

#pragma mark - Controls

- (void)tick {
    BOOL playing = _player.isPlaying;
    UIImageSymbolConfiguration *config =
        [UIImageSymbolConfiguration configurationWithPointSize:38 weight:UIImageSymbolWeightSemibold];
    [_playButton setImage:[UIImage systemImageNamed:(playing ? @"pause.fill" : @"play.fill") withConfiguration:config]
                 forState:UIControlStateNormal];

    int length = _player.media.length.intValue;
    int time = _player.time.intValue;
    BOOL seekable = !_live && length > 0;
    _slider.hidden = !seekable;
    _elapsedLabel.hidden = !seekable;
    _remainingLabel.hidden = !seekable;
    _liveLabel.hidden = !_live;
    _backButton.hidden = !seekable;
    _forwardButton.hidden = !seekable;
    if (seekable && !_scrubbing) {
        _slider.value = (float)time / (float)length;
        _elapsedLabel.text = FormatTime(time);
        _remainingLabel.text = [@"-" stringByAppendingString:FormatTime(length - time)];
    }
    // Playing for real once the position moves AND the video surface has a frame (so we don't fade
    // out the loading overlay into a black screen before the first keyframe renders).
    // The picture counts as moving too: VLC's clock can pause for a moment while frames still show.
    VLCMediaStats stats = _player.media.statistics;
    if (!_loaded && !_firstDataLogged && stats.readBytes > 0) {
        _firstDataLogged = YES;
        XtreamLog(@"First data after %.2fs (read=%dKB, in=%.1fMbps)",
                  CFAbsoluteTimeGetCurrent() - _itemStartedAt, stats.readBytes / 1024, stats.inputBitrate * 8.0);
    }
    int displayed = stats.displayedPictures;
    BOOL moving = playing && ((time > 0 && time != _lastTime) || displayed != _lastDisplayed);
    _lastDisplayed = displayed;
    CGSize videoSize = _player.videoSize;
    BOOL videoReady = (_player.hasVideoOut && videoSize.width > 0) || time > 3000;
    if (moving) {
        _stalledTicks = 0;
    } else if (playing) {
        _stalledTicks++;
    }
    // The cover never holds longer than 3 s at start: once VLC is playing, it is released even
    // if the first frame has not arrived yet (the user accepted a short start with a brief black frame).
    double sinceStart = CFAbsoluteTimeGetCurrent() - _itemStartedAt;
    BOOL capped = !_loaded && playing && sinceStart >= 3.0;
    if ((moving && (_loaded || videoReady)) || capped) {
        if (!_loaded) {
            double elapsed = CFAbsoluteTimeGetCurrent() - _itemStartedAt;
            XtreamLog(@"%@ at %.2fs (%.0fx%.0f, in=%.1fMbps, demux=%.1fMbps, read=%.1fMB, demuxRead=%.1fMB, disp=%d, lost=%d)",
                      capped && !videoReady ? @"Cover released (3s cap, no frame yet)" : @"First frame",
                      elapsed, videoSize.width, videoSize.height, stats.inputBitrate * 8.0, stats.demuxBitrate * 8.0,
                      stats.readBytes / (1024.0 * 1024.0), stats.demuxReadBytes / (1024.0 * 1024.0),
                      stats.displayedPictures, stats.lostPictures);
            [self markLoaded];
            [self hideLoading];
        } else {
            if (_bufferingActive) {
                double dur = CFAbsoluteTimeGetCurrent() - _bufferStartedAt;
                _totalBufferSec += dur;
                _bufferingActive = NO;
                double aheadMB = (stats.readBytes - stats.demuxReadBytes) / (1024.0 * 1024.0);
                XtreamLog(@"Buffer #%d ended after %.2fs at %@ (in=%.1fMbps, demux=%.1fMbps, ahead=%.1fMB)",
                          _bufferCount, dur, FormatTime(time), stats.inputBitrate * 8.0, stats.demuxBitrate * 8.0, aheadMB);
            }
            if (_loadingVisible) {
                [self hideLoading];
            }
        }
    } else if (playing && _loaded && _stalledTicks >= 6) {
        // Three seconds with neither the clock nor the picture moving: a real stall.
        if (_stalledTicks == 6) {
            if (!_bufferingActive) {
                _bufferingActive = YES;
                _bufferCount++;
                _bufferStartedAt = CFAbsoluteTimeGetCurrent();
            }
            double aheadMB = (stats.readBytes - stats.demuxReadBytes) / (1024.0 * 1024.0);
            XtreamLog(@"Stall #%d at %@ (in=%.1fMbps, demux=%.1fMbps, read=%.1fMB, demuxRead=%.1fMB, ahead=%.1fMB, disp=%d, lost=%d, decV=%d, lostA=%d, avail=%zuMB)",
                      _bufferCount, FormatTime(time), stats.inputBitrate * 8.0, stats.demuxBitrate * 8.0,
                      stats.readBytes / (1024.0 * 1024.0), stats.demuxReadBytes / (1024.0 * 1024.0), aheadMB,
                      stats.displayedPictures, stats.lostPictures, stats.decodedVideo, stats.lostAudioBuffers,
                      os_proc_available_memory() / (1024 * 1024));
            [self probeSpeedForURL:_currentURL];
        }
        [self showLoading];
    } else if (!playing && _loaded && _loadingVisible) {
        [self hideLoading];
    }
    if (_loaded) {
        [self logTracksIfReady:length];
        CFAbsoluteTime now = CFAbsoluteTimeGetCurrent();
        if (now - _lastStatsAt >= 5.0) {
            _lastStatsAt = now;
            double aheadMB = (stats.readBytes - stats.demuxReadBytes) / (1024.0 * 1024.0);
            XtreamLog(@"Stats @ %@: in=%.1fMbps demux=%.1fMbps read=%.1fMB demuxRead=%.1fMB ahead=%.1fMB disp=%d lost=%d decV=%d lostA=%d bufs=%d",
                      FormatTime(time), stats.inputBitrate * 8.0, stats.demuxBitrate * 8.0,
                      stats.readBytes / (1024.0 * 1024.0), stats.demuxReadBytes / (1024.0 * 1024.0), aheadMB,
                      stats.displayedPictures, stats.lostPictures, stats.decodedVideo, stats.lostAudioBuffers, _bufferCount);
        }
    }
    _lastTime = time;
    // The card counts down the last seconds of an episode (not live, and only with a next one).
    double remaining = (length - time) / 1000.0;
    BOOL due = !_live && _upNextSeconds > 0 && _index + 1 < (NSInteger)_items.count && _loaded &&
               length > 2 * _upNextSeconds * 1000 && remaining > 0 && remaining <= _upNextSeconds;
    [self setUpNextRemaining:due ? remaining : 0];
    if (playing && CFAbsoluteTimeGetCurrent() - _reportedAt >= 10) {
        [self reportProgress:NO];
    }
}

- (void)refreshButtons {
    _previousButton.hidden = _items.count < 2;
    _nextButton.hidden = _items.count < 2;
    _previousButton.enabled = _index > 0;
    _nextButton.enabled = _index + 1 < (NSInteger)_items.count;
    _previousButton.alpha = _previousButton.enabled ? 1 : 0.35;
    _nextButton.alpha = _nextButton.enabled ? 1 : 0.35;
}

- (void)scrubBegan {
    _scrubbing = YES;
    [_hideTimer invalidate];
}

- (void)scrubMoved {
    int length = _player.media.length.intValue;
    int time = (int)(_slider.value * length);
    _elapsedLabel.text = FormatTime(time);
    _remainingLabel.text = [@"-" stringByAppendingString:FormatTime(length - time)];
}

- (void)scrubEnded {
    _player.position = _slider.value;
    _scrubbing = NO;
    [self showControls];
}

- (void)handleHover:(UIHoverGestureRecognizer *)hover API_AVAILABLE(ios(13.4)) {
    if (hover.state == UIGestureRecognizerStateBegan || hover.state == UIGestureRecognizerStateChanged) {
        [self showControls];
    }
}

- (void)pressesBegan:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    [self showControls];
    [super pressesBegan:presses withEvent:event];
}

- (void)toggleControls {
    if (_controlsVisible) {
        [self hideControls];
    } else {
        [self showControls];
    }
}

- (void)showControls {
    _controlsVisible = YES;
    [UIView animateWithDuration:0.2 animations:^{ self->_controls.alpha = 1; }];
    [self setNeedsStatusBarAppearanceUpdate];
    [_hideTimer invalidate];
    _hideTimer = [NSTimer scheduledTimerWithTimeInterval:4.0 target:self selector:@selector(hideControls)
                                                userInfo:nil repeats:NO];
}

- (void)hideControls {
    if ((_loaded && !_player.isPlaying) || _scrubbing) {
        return;
    }
    _controlsVisible = NO;
    [UIView animateWithDuration:0.25 animations:^{ self->_controls.alpha = 0; }];
    [self setNeedsStatusBarAppearanceUpdate];
}

- (NSArray<UIMenuElement *> *)trackMenuElements {
    NSMutableArray<UIMenuElement *> *groups = [NSMutableArray array];

    NSArray *audioNames = _player.audioTrackNames;
    NSArray *audioIndexes = _player.audioTrackIndexes;
    NSMutableArray<UIMenuElement *> *audio = [NSMutableArray array];
    for (NSUInteger i = 0; i < audioNames.count && i < audioIndexes.count; i++) {
        int index = [audioIndexes[i] intValue];
        UIAction *action = [UIAction actionWithTitle:audioNames[i] image:nil identifier:nil
                                              handler:^(UIAction *_) { self->_player.currentAudioTrackIndex = index; }];
        action.state = index == _player.currentAudioTrackIndex ? UIMenuElementStateOn : UIMenuElementStateOff;
        [audio addObject:action];
    }
    if (audio.count > 0) {
        [groups addObject:[UIMenu menuWithTitle:@"Audio" image:[UIImage systemImageNamed:@"speaker.wave.2"]
                                      identifier:nil options:0 children:audio]];
    }

    NSArray *subNames = _player.videoSubTitlesNames;
    NSArray *subIndexes = _player.videoSubTitlesIndexes;
    NSMutableArray<UIMenuElement *> *subtitles = [NSMutableArray array];
    for (NSUInteger i = 0; i < subNames.count && i < subIndexes.count; i++) {
        int index = [subIndexes[i] intValue];
        UIAction *action = [UIAction actionWithTitle:subNames[i] image:nil identifier:nil
                                              handler:^(UIAction *_) { self->_player.currentVideoSubTitleIndex = index; }];
        action.state = index == _player.currentVideoSubTitleIndex ? UIMenuElementStateOn : UIMenuElementStateOff;
        [subtitles addObject:action];
    }
    if (subtitles.count > 0) {
        [groups addObject:[UIMenu menuWithTitle:@"Subtitles" image:[UIImage systemImageNamed:@"captions.bubble"]
                                      identifier:nil options:0 children:subtitles]];
    }

    if (groups.count == 0) {
        UIAction *none = [UIAction actionWithTitle:@"No audio or subtitle tracks yet" image:nil identifier:nil
                                            handler:^(UIAction *_) {}];
        none.attributes = UIMenuElementAttributesDisabled;
        return @[none];
    }
    return groups;
}

#pragma mark - VLCMediaPlayerDelegate

- (void)mediaPlayerStateChanged:(NSNotification *)notification {
#ifdef DEBUG
    NSLog(@"[xtream-vlc] state=%ld playing=%d seekable=%d", (long)_player.state, _player.isPlaying, _player.isSeekable);
#endif
    VLCMediaPlayerState st = _player.state;
    BOOL stateChanged = (st != _lastPlayerState);
    _lastPlayerState = st;
    switch (st) {
        case VLCMediaPlayerStateOpening:
        case VLCMediaPlayerStateBuffering:
            // Once the video is going, stalls are judged by the position (see tick).
            if (!_loaded) {
                if (stateChanged) {
                    XtreamLog(@"Startup state %@ at %.2fs", st == VLCMediaPlayerStateOpening ? @"opening" : @"buffering",
                              CFAbsoluteTimeGetCurrent() - _itemStartedAt);
                }
                [self showLoading];
            }
            break;
        case VLCMediaPlayerStatePlaying:
            // The loading screen goes once the position moves (see tick), not on this state, so a
            // stall that VLC reports as "playing" keeps the title flashing.
            _statusLabel.text = @"";
            if (!_loaded && stateChanged) {
                XtreamLog(@"Startup state playing at %.2fs", CFAbsoluteTimeGetCurrent() - _itemStartedAt);
            }
            break;
        case VLCMediaPlayerStateEnded:
            if (!_live && _items.count > 0) {
                double length = _player.media.length.intValue / 1000.0;
                xtream_native_progress((long)_index, length, length, 0);
            }
            if (_index + 1 < (NSInteger)_items.count) {
                [self nextItem];
            } else {
                [self hideLoading];
                [self showControls];
            }
            break;
        case VLCMediaPlayerStateError: {
            VLCMediaStats s = _player.media.statistics;
            XtreamLog(@"VLC error state (read=%dMB, in=%.1fMbps, disp=%d, lost=%d)",
                      s.readBytes / (1024 * 1024), s.inputBitrate * 8.0, s.displayedPictures, s.lostPictures);
            [self hideLoading];
            _statusLabel.text = @"Could not play this stream.\nCheck your connection and try again.";
            [_hideTimer invalidate];
            _controlsVisible = YES;
            _controls.alpha = 1;
            break;
        }
        default:
            break;
    }
}

#pragma mark - Appearance

- (BOOL)prefersStatusBarHidden {
    return !_controlsVisible;
}

- (BOOL)prefersHomeIndicatorAutoHidden {
    return YES;
}

- (UIInterfaceOrientationMask)supportedInterfaceOrientations {
    return UIInterfaceOrientationMaskLandscape;
}

@end

#pragma mark - Multi-view

// Two to four live channels at once, each with its own VLC player. Tap a tile for its sound,
// double-tap to zoom it to the whole screen and back.
@interface XtreamMultiViewController : UIViewController <VLCMediaPlayerDelegate>
- (void)loadRequest:(NSDictionary *)request;
- (void)closePlayer;
@end

static XtreamMultiViewController *gMultiRef;

@implementation XtreamMultiViewController {
    NSArray<NSDictionary *> *_items;
    NSMutableArray<VLCMediaPlayer *> *_players;
    NSMutableArray<UIView *> *_tiles;
    NSMutableArray<UIActivityIndicatorView *> *_spinners;
    NSMutableArray<UILabel *> *_labels;
    NSInteger _audio;
    NSInteger _zoomed;
    UIButton *_closeButton;
    BOOL _closing;
}

- (void)loadRequest:(NSDictionary *)request {
    NSArray *items = [request[@"items"] isKindOfClass:NSArray.class] ? request[@"items"] : @[];
    _items = [items subarrayWithRange:NSMakeRange(0, MIN(items.count, (NSUInteger)4))];
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = UIColor.blackColor;
    ActivateAudioSession();
    NSNotificationCenter *nc = NSNotificationCenter.defaultCenter;
    [nc addObserver:self selector:@selector(audioSessionInterrupted:)
               name:AVAudioSessionInterruptionNotification object:AVAudioSession.sharedInstance];
    [nc addObserver:self selector:@selector(mediaServicesReset:)
               name:AVAudioSessionMediaServicesWereResetNotification object:AVAudioSession.sharedInstance];

    _players = [NSMutableArray array];
    _tiles = [NSMutableArray array];
    _spinners = [NSMutableArray array];
    _labels = [NSMutableArray array];
    _zoomed = -1;
    for (NSUInteger i = 0; i < _items.count; i++) {
        UIView *tile = [[UIView alloc] init];
        tile.backgroundColor = UIColor.blackColor;
        tile.clipsToBounds = YES;
        tile.layer.borderColor = [UIColor colorWithRed:0.55 green:0.42 blue:1 alpha:1].CGColor;
        tile.tag = (NSInteger)i;
        UIView *video = [[UIView alloc] init];
        video.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
        video.userInteractionEnabled = NO;
        [tile addSubview:video];

        UITapGestureRecognizer *doubleTap = [[UITapGestureRecognizer alloc] initWithTarget:self action:@selector(tileDoubleTapped:)];
        doubleTap.numberOfTapsRequired = 2;
        UITapGestureRecognizer *tap = [[UITapGestureRecognizer alloc] initWithTarget:self action:@selector(tileTapped:)];
        [tap requireGestureRecognizerToFail:doubleTap];
        [tile addGestureRecognizer:doubleTap];
        [tile addGestureRecognizer:tap];

        UIActivityIndicatorView *spinner = [[UIActivityIndicatorView alloc] initWithActivityIndicatorStyle:UIActivityIndicatorViewStyleMedium];
        spinner.color = UIColor.whiteColor;
        spinner.hidesWhenStopped = YES;
        [spinner startAnimating];
        [tile addSubview:spinner];

        UILabel *label = [[UILabel alloc] init];
        label.textColor = UIColor.whiteColor;
        label.font = [UIFont systemFontOfSize:12 weight:UIFontWeightSemibold];
        label.backgroundColor = [UIColor colorWithWhite:0 alpha:0.6];
        label.layer.cornerRadius = 11;
        label.clipsToBounds = YES;
        label.textAlignment = NSTextAlignmentCenter;
        [tile addSubview:label];

        [self.view addSubview:tile];
        [_tiles addObject:tile];
        [_spinners addObject:spinner];
        [_labels addObject:label];

        VLCMediaPlayer *player = [[VLCMediaPlayer alloc] initWithOptions:@[@"--avcodec-hw=videotoolbox", @"--http-reconnect"]];
        player.delegate = self;
        player.drawable = video;
        NSURL *url = [NSURL URLWithString:_items[i][@"url"]];
        if (url) {
            VLCMedia *media = [VLCMedia mediaWithURL:url];
            [media addOptions:@{@"network-caching": @3000}];
            player.media = media;
            [player play];
        }
        [_players addObject:player];
    }

    _closeButton = SymbolButton(@"xmark", 18);
    _closeButton.backgroundColor = [UIColor colorWithWhite:0 alpha:0.55];
    _closeButton.layer.cornerRadius = 22;
    [_closeButton addTarget:self action:@selector(closePlayer) forControlEvents:UIControlEventTouchUpInside];
    [self.view addSubview:_closeButton];
    [NSLayoutConstraint activateConstraints:@[
        [_closeButton.leadingAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.leadingAnchor constant:16],
        [_closeButton.topAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.topAnchor constant:12],
        [_closeButton.widthAnchor constraintEqualToConstant:44],
        [_closeButton.heightAnchor constraintEqualToConstant:44],
    ]];
    [UIApplication.sharedApplication setIdleTimerDisabled:YES];
    [self selectAudio:0];
}

- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    CGRect bounds = self.view.bounds;
    NSUInteger count = _tiles.count;
    CGFloat w = bounds.size.width / 2;
    CGFloat h = count <= 2 ? bounds.size.height : bounds.size.height / 2;
    for (NSUInteger i = 0; i < count; i++) {
        UIView *tile = _tiles[i];
        BOOL zoomed = _zoomed == (NSInteger)i;
        tile.hidden = _zoomed >= 0 && !zoomed;
        tile.frame = zoomed ? bounds : CGRectMake((i % 2) * w, (i / 2) * h, w, h);
        tile.subviews.firstObject.frame = tile.bounds;
        _spinners[i].center = CGPointMake(CGRectGetMidX(tile.bounds), CGRectGetMidY(tile.bounds));
        UILabel *label = _labels[i];
        CGSize size = [label sizeThatFits:CGSizeMake(tile.bounds.size.width - 40, 22)];
        label.frame = CGRectMake(12, tile.bounds.size.height - 34, MIN(size.width + 22, tile.bounds.size.width - 24), 22);
    }
    [self.view bringSubviewToFront:_closeButton];
}

- (void)selectAudio:(NSInteger)index {
    _audio = index;
    for (NSUInteger i = 0; i < _players.count; i++) {
        BOOL active = (NSInteger)i == index;
        _players[i].audio.muted = !active;
        _tiles[i].layer.borderWidth = active && _players.count > 1 ? 3 : 0;
        NSString *title = [_items[i][@"title"] isKindOfClass:NSString.class] ? _items[i][@"title"] : @"";
        _labels[i].text = active ? [@"🔊 " stringByAppendingString:title] : title;
    }
    [self.view setNeedsLayout];
}

- (void)tileTapped:(UITapGestureRecognizer *)tap {
    [self selectAudio:tap.view.tag];
}

- (void)tileDoubleTapped:(UITapGestureRecognizer *)tap {
    _zoomed = _zoomed == tap.view.tag ? -1 : tap.view.tag;
    [self selectAudio:tap.view.tag];
    [UIView animateWithDuration:0.2 animations:^{ [self.view layoutIfNeeded]; }];
}

- (void)mediaPlayerStateChanged:(NSNotification *)notification {
    NSUInteger index = [_players indexOfObject:notification.object];
    if (index == NSNotFound) {
        return;
    }
    VLCMediaPlayer *player = _players[index];
    if (player.state == VLCMediaPlayerStatePlaying || player.state == VLCMediaPlayerStateError) {
        [_spinners[index] stopAnimating];
    }
    if (player.state == VLCMediaPlayerStateError) {
        _labels[index].text = @"Could not play this channel";
        [self.view setNeedsLayout];
    }
}

- (void)audioSessionInterrupted:(NSNotification *)notification {
    NSUInteger type = [notification.userInfo[AVAudioSessionInterruptionTypeKey] unsignedIntegerValue];
    if (type == AVAudioSessionInterruptionTypeBegan) {
        XtreamLog(@"Multi-view audio interruption began");
        for (VLCMediaPlayer *player in _players) {
            [player pause];
        }
    } else if (type == AVAudioSessionInterruptionTypeEnded) {
        XtreamLog(@"Multi-view audio interruption ended");
        ActivateAudioSession();
        for (VLCMediaPlayer *player in _players) {
            [player play];
        }
        [self selectAudio:_audio];
    }
}

- (void)mediaServicesReset:(NSNotification *)notification {
    XtreamLog(@"Multi-view audio media services reset");
    ActivateAudioSession();
    [self selectAudio:_audio];
}

- (void)dealloc {
    [NSNotificationCenter.defaultCenter removeObserver:self];
}

- (void)closePlayer {
    if (_closing) {
        return;
    }
    _closing = YES;
    XtreamLog(@"Closing multi-view player");
    if (gMultiRef == self) {
        gMultiRef = nil;
    }
    [NSNotificationCenter.defaultCenter removeObserver:self];
    NSArray<VLCMediaPlayer *> *players = [_players copy];
    for (VLCMediaPlayer *player in players) {
        player.delegate = nil;
        [player pause];
        player.drawable = nil;
    }
    [UIApplication.sharedApplication setIdleTimerDisabled:NO];
    UIViewController *presenting = self.presentingViewController;
    void (^finish)(void) = ^{
        if (presenting) {
            [presenting.view.window makeKeyAndVisible];
            [presenting.view setNeedsLayout];
            [presenting.view setNeedsDisplay];
        }
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            for (VLCMediaPlayer *player in players) {
                [player stop];
            }
        });
    };
    if (presenting) {
        [self dismissViewControllerAnimated:YES completion:finish];
    } else {
        finish();
    }
}

- (void)viewDidDisappear:(BOOL)animated {
    [super viewDidDisappear:animated];
    if (self.isBeingDismissed || self.presentingViewController == nil) {
        gMultiRef = nil;
    }
}

- (BOOL)prefersStatusBarHidden {
    return YES;
}

- (BOOL)prefersHomeIndicatorAutoHidden {
    return YES;
}

- (UIInterfaceOrientationMask)supportedInterfaceOrientations {
    return UIInterfaceOrientationMaskLandscape;
}

@end

#pragma mark - C interface used by Rust

static UIViewController *TopViewController(void) {
    UIWindow *keyWindow = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:UIWindowScene.class] || scene.activationState != UISceneActivationStateForegroundActive) {
            continue;
        }
        UIWindowScene *windowScene = (UIWindowScene *)scene;
        for (UIWindow *window in windowScene.windows) {
            if (window.isKeyWindow) {
                keyWindow = window;
            }
        }
        if (!keyWindow) {
            keyWindow = windowScene.windows.firstObject;
        }
    }
    UIViewController *top = keyWindow.rootViewController;
    while (top.presentedViewController) {
        top = top.presentedViewController;
    }
    return top;
}

// One full-screen player at a time: switching between single and multi-view closes the other
// first, and presents once its dismissal has finished.
static void PresentRequest(NSDictionary *request) {
    BOOL multi = [request[@"multiview"] boolValue];
    if (multi ? (gPlayerRef || gMultiRef) : gMultiRef != nil) {
        [gPlayerRef closePlayer];
        [gMultiRef closePlayer];
        gPlayerRef = nil;
        gMultiRef = nil;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.6 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
            PresentRequest(request);
        });
        return;
    }
    if (multi) {
        XtreamMultiViewController *multiView = [[XtreamMultiViewController alloc] init];
        multiView.modalPresentationStyle = UIModalPresentationOverFullScreen;
        multiView.modalPresentationCapturesStatusBarAppearance = YES;
        [multiView loadRequest:request];
        gMultiRef = multiView;
        [TopViewController() presentViewController:multiView animated:YES completion:nil];
        return;
    }
    if (gPlayerRef) {
        [gPlayerRef loadRequest:request];
        return;
    }
    XtreamPlayerViewController *player = [[XtreamPlayerViewController alloc] init];
    player.modalPresentationStyle = UIModalPresentationOverFullScreen;
    player.modalPresentationCapturesStatusBarAppearance = YES;
    [player loadRequest:request];
    gPlayerRef = player;
    [TopViewController() presentViewController:player animated:YES completion:nil];
}

void xtream_native_play(const char *request_json) {
    NSData *data = [NSData dataWithBytes:request_json length:strlen(request_json)];
    dispatch_async(dispatch_get_main_queue(), ^{
        NSDictionary *request = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
        if ([request isKindOfClass:NSDictionary.class]) {
            PresentRequest(request);
        }
    });
}

void xtream_native_stop(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [gPlayerRef closePlayer];
        [gMultiRef closePlayer];
    });
}

// The text on the system pasteboard, as a malloc'd C string (free it with xtream_native_free).
// Slint's text fields only paste on the Cmd+V shortcut, so the login form reads it through here.
char *xtream_native_clipboard_text(void) {
    __block char *result = NULL;
    void (^read)(void) = ^{
        NSString *text = UIPasteboard.generalPasteboard.string;
        if (text) {
            result = strdup(text.UTF8String);
        }
    };
    if ([NSThread isMainThread]) {
        read();
    } else {
        dispatch_sync(dispatch_get_main_queue(), read);
    }
    return result;
}

void xtream_native_free(char *text) {
    free(text);
}

void xtream_native_open_url(const char *url) {
    NSString *string = [NSString stringWithUTF8String:url];
    dispatch_async(dispatch_get_main_queue(), ^{
        NSURL *target = [NSURL URLWithString:string];
        if (target) {
            [UIApplication.sharedApplication openURL:target options:@{} completionHandler:nil];
        }
    });
}

void xtream_native_share_file(const char *path) {
    if (!path) {
        return;
    }
    NSString *string = [NSString stringWithUTF8String:path];
    dispatch_async(dispatch_get_main_queue(), ^{
        NSURL *fileURL = [NSURL fileURLWithPath:string];
        UIViewController *top = TopViewController();
        if (!fileURL || !top) {
            return;
        }
        UIActivityViewController *sheet =
            [[UIActivityViewController alloc] initWithActivityItems:@[ fileURL ] applicationActivities:nil];
        UIPopoverPresentationController *popover = sheet.popoverPresentationController;
        if (popover) {
            popover.sourceView = top.view;
            popover.sourceRect = CGRectMake(CGRectGetMidX(top.view.bounds), CGRectGetMidY(top.view.bounds), 1, 1);
            popover.permittedArrowDirections = 0;
        }
        [top presentViewController:sheet animated:YES completion:nil];
    });
}

#pragma mark - Sync folder

// The sync folder lives outside the app's sandbox (iCloud Drive, another Files provider), so the
// app keeps a bookmark to it and asks for access around each sync.
static NSString *const kSyncBookmark = @"xtream.syncFolderBookmark";
static NSURL *gSyncFolder;

@interface XtreamFolderPicker : NSObject <UIDocumentPickerDelegate>
@end

@implementation XtreamFolderPicker
- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    NSURL *url = urls.firstObject;
    if (!url) {
        return;
    }
    BOOL scoped = [url startAccessingSecurityScopedResource];
    NSData *bookmark = [url bookmarkDataWithOptions:0 includingResourceValuesForKeys:nil relativeToURL:nil error:nil];
    if (scoped) {
        [url stopAccessingSecurityScopedResource];
    }
    if (bookmark) {
        [NSUserDefaults.standardUserDefaults setObject:bookmark forKey:kSyncBookmark];
        xtream_sync_folder_chosen(url.lastPathComponent.UTF8String);
    }
}
@end

static XtreamFolderPicker *gFolderPicker;

void xtream_sync_pick_folder(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!gFolderPicker) {
            gFolderPicker = [[XtreamFolderPicker alloc] init];
        }
        UIDocumentPickerViewController *picker =
            [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[ UTTypeFolder ]];
        picker.delegate = gFolderPicker;
        [TopViewController() presentViewController:picker animated:YES completion:nil];
    });
}

// Starts access to the chosen folder and returns its path (malloc'd; free with xtream_native_free),
// or NULL when no folder was chosen or it can't be reached. Pair with xtream_sync_end.
char *xtream_sync_begin(void) {
    NSData *bookmark = [NSUserDefaults.standardUserDefaults dataForKey:kSyncBookmark];
    if (!bookmark) {
        return NULL;
    }
    BOOL stale = NO;
    NSURL *url = [NSURL URLByResolvingBookmarkData:bookmark options:0 relativeToURL:nil
                               bookmarkDataIsStale:&stale error:nil];
    if (!url) {
        return NULL;
    }
    BOOL scoped = [url startAccessingSecurityScopedResource];
    if (stale) {
        NSData *fresh = [url bookmarkDataWithOptions:0 includingResourceValuesForKeys:nil relativeToURL:nil error:nil];
        if (fresh) {
            [NSUserDefaults.standardUserDefaults setObject:fresh forKey:kSyncBookmark];
        }
    }
    gSyncFolder = scoped ? url : nil;
    return strdup(url.path.UTF8String);
}

void xtream_sync_end(void) {
    [gSyncFolder stopAccessingSecurityScopedResource];
    gSyncFolder = nil;
}

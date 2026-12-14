import CoreGraphics
import Darwin
import Foundation

guard CommandLine.arguments.count == 2,
      let processID = Int32(CommandLine.arguments[1]) else {
    exit(2)
}

let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
guard let windows = CGWindowListCopyWindowInfo(options, kCGNullWindowID)
        as? [[String: Any]] else {
    exit(1)
}

for window in windows {
    guard let owner = window[kCGWindowOwnerPID as String] as? NSNumber,
          owner.int32Value == processID,
          let layer = window[kCGWindowLayer as String] as? NSNumber,
          layer.intValue == 0,
          let number = window[kCGWindowNumber as String] as? NSNumber else {
        continue
    }

    print(number.uint32Value)
    exit(0)
}

exit(1)

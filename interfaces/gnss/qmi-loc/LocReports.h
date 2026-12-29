//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

#pragma once

#include <cstdint>
#include <optional>
#include <set>
#include <vector>

#include <aidl/android/hardware/gnss/GnssLocation.h>
#include <aidl/android/hardware/gnss/IGnssCallback.h>

#include "QmiMessage.h"

namespace aidl::android::hardware::gnss {

// The position of a position report without elapsedRealtime; nullopt if it
// has no final fix.
std::optional<GnssLocation> ParsePosition(const QmiMessage& report);

// The satellites (in the numbering of the modem) a fix was made with.
std::set<uint16_t> ParseSatellitesUsed(const QmiMessage& report);

// The satellites of a satellite report. `used`: see ParseSatellitesUsed().
std::vector<IGnssCallback::GnssSvInfo> ParseSatellites(const QmiMessage& report,
                                                       const std::set<uint16_t>& used);

}  // namespace aidl::android::hardware::gnss

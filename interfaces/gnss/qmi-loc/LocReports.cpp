//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

#include "LocReports.h"

#include <cmath>

namespace aidl::android::hardware::gnss {

namespace {

using GnssSvInfo = IGnssCallback::GnssSvInfo;
using GnssSvFlags = IGnssCallback::GnssSvFlags;

constexpr uint32_t kSessionSuccess = 0;

// Which fields of a satellite are valid.
constexpr uint32_t kValidSystem = 1 << 0;
constexpr uint32_t kValidId = 1 << 1;
constexpr uint32_t kValidNavigationData = 1 << 4;
constexpr uint32_t kValidElevation = 1 << 5;
constexpr uint32_t kValidAzimuth = 1 << 6;
constexpr uint32_t kValidSignal = 1 << 7;

// Android wants the radius that holds the position with 68% probability.
double To68Percent(double radius, std::optional<uint8_t> confidence) {
    if (!confidence.has_value() || *confidence == 0 || *confidence >= 100) return radius;
    return radius * std::sqrt(std::log(1 - 0.68) / std::log(1 - *confidence / 100.0));
}

// Turns the satellite numbers of the modem, distinct over all systems, into
// those of Android. False for a satellite that is not identified.
bool Identify(uint32_t system, uint16_t id, GnssSvInfo* info) {
    struct Range {
        uint32_t system;
        uint16_t first;
        uint16_t last;
        int offset;
        GnssConstellationType constellation;
    };
    static constexpr Range kRanges[] = {
            {1, 1, 32, 0, GnssConstellationType::GPS},
            {2, 301, 336, -300, GnssConstellationType::GALILEO},
            {3, 33, 64, 87, GnssConstellationType::SBAS},
            {4, 201, 263, -200, GnssConstellationType::BEIDOU},
            {5, 65, 96, -64, GnssConstellationType::GLONASS},
            {6, 193, 202, 0, GnssConstellationType::QZSS},
    };
    for (const Range& range : kRanges) {
        if (system != range.system || id < range.first || id > range.last) continue;
        info->svid = id + range.offset;
        info->constellation = range.constellation;
        return true;
    }
    return false;
}

}  // namespace

std::optional<GnssLocation> ParsePosition(const QmiMessage& report) {
    const auto latitude = report.Get<double>(0x10);
    const auto longitude = report.Get<double>(0x11);
    if (report.Get<uint32_t>(0x01) != kSessionSuccess || !latitude || !longitude) {
        return std::nullopt;
    }

    GnssLocation location;
    location.gnssLocationFlags = GnssLocation::HAS_LAT_LONG;
    location.latitudeDegrees = *latitude;
    location.longitudeDegrees = *longitude;
    const auto set = [&](uint8_t tag, int flag, double* field) {
        const auto value = report.Get<float>(tag);
        if (!value.has_value() || !std::isfinite(*value)) return;
        *field = *value;
        location.gnssLocationFlags |= flag;
    };
    set(0x12, GnssLocation::HAS_HORIZONTAL_ACCURACY, &location.horizontalAccuracyMeters);
    set(0x18, GnssLocation::HAS_SPEED, &location.speedMetersPerSec);
    set(0x19, GnssLocation::HAS_SPEED_ACCURACY, &location.speedAccuracyMetersPerSecond);
    set(0x1a, GnssLocation::HAS_ALTITUDE, &location.altitudeMeters);
    set(0x1c, GnssLocation::HAS_VERTICAL_ACCURACY, &location.verticalAccuracyMeters);
    set(0x20, GnssLocation::HAS_BEARING, &location.bearingDegrees);
    set(0x21, GnssLocation::HAS_BEARING_ACCURACY, &location.bearingAccuracyDegrees);
    location.horizontalAccuracyMeters =
            To68Percent(location.horizontalAccuracyMeters, report.Get<uint8_t>(0x16));
    location.timestampMillis = static_cast<int64_t>(report.Get<uint64_t>(0x25).value_or(0));
    return location;
}

std::set<uint16_t> ParseSatellitesUsed(const QmiMessage& report) {
    std::set<uint16_t> used;
    const auto bytes = report.Bytes(0x2c);
    if (!bytes.has_value() || bytes->empty()) return used;
    for (size_t i = 0; i < (*bytes)[0] && 1 + 2 * (i + 1) <= bytes->size(); ++i) {
        used.insert(QmiMessage::Load<uint16_t>(bytes->data() + 1 + 2 * i));
    }
    return used;
}

std::vector<GnssSvInfo> ParseSatellites(const QmiMessage& report,
                                        const std::set<uint16_t>& used) {
    // Valid fields, system, ID, health, status, navigation data, elevation,
    // azimuth, signal; packed.
    constexpr size_t kSize = 4 + 4 + 2 + 1 + 4 + 1 + 4 + 4 + 4;
    std::vector<GnssSvInfo> satellites;
    const auto bytes = report.Bytes(0x10);
    if (!bytes.has_value() || bytes->empty()) return satellites;
    for (size_t i = 0; i < (*bytes)[0] && 1 + kSize * (i + 1) <= bytes->size(); ++i) {
        const uint8_t* entry = bytes->data() + 1 + kSize * i;
        const uint32_t valid = QmiMessage::Load<uint32_t>(entry);
        const uint16_t id = QmiMessage::Load<uint16_t>(entry + 8);
        GnssSvInfo info;
        if (!(valid & kValidSystem) || !(valid & kValidId) ||
            !Identify(QmiMessage::Load<uint32_t>(entry + 4), id, &info)) {
            continue;
        }
        info.svFlag = static_cast<int>(GnssSvFlags::NONE);
        if (valid & kValidNavigationData) {
            if (entry[15] & 1) info.svFlag |= static_cast<int>(GnssSvFlags::HAS_EPHEMERIS_DATA);
            if (entry[15] & 2) info.svFlag |= static_cast<int>(GnssSvFlags::HAS_ALMANAC_DATA);
        }
        if (used.count(id) != 0) info.svFlag |= static_cast<int>(GnssSvFlags::USED_IN_FIX);
        if (valid & kValidElevation) info.elevationDegrees = QmiMessage::Load<float>(entry + 16);
        if (valid & kValidAzimuth) info.azimuthDegrees = QmiMessage::Load<float>(entry + 20);
        if (valid & kValidSignal) info.cN0Dbhz = QmiMessage::Load<float>(entry + 24);
        satellites.push_back(std::move(info));
    }
    return satellites;
}

}  // namespace aidl::android::hardware::gnss

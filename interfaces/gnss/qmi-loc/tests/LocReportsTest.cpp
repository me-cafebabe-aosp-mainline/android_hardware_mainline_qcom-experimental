//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

#include <gtest/gtest.h>

#include "LocReports.h"

namespace aidl::android::hardware::gnss {

namespace {

using GnssSvFlags = IGnssCallback::GnssSvFlags;

QmiMessage Indication(const std::vector<uint8_t>& elements) {
    std::vector<uint8_t> data = {4, 0, 0, 0x24, 0};
    data.push_back(elements.size() & 0xff);
    data.push_back(elements.size() >> 8);
    data.insert(data.end(), elements.begin(), elements.end());
    return *QmiMessage::Parse(data.data(), data.size());
}

template <typename T>
void Append(std::vector<uint8_t>* data, T value) {
    const auto* bytes = reinterpret_cast<const uint8_t*>(&value);
    data->insert(data->end(), bytes, bytes + sizeof(value));
}

void AppendSatellite(std::vector<uint8_t>* data, uint32_t valid, uint32_t system, uint16_t id) {
    Append<uint32_t>(data, valid);
    Append<uint32_t>(data, system);
    Append<uint16_t>(data, id);
    Append<uint8_t>(data, 1);
    Append<uint32_t>(data, 2);
    Append<uint8_t>(data, 3);
    Append<float>(data, 45);
    Append<float>(data, 180);
    Append<float>(data, 33);
}

}  // namespace

TEST(QmiMessageTest, RoundTrip) {
    QmiMessage message(QmiMessage::Type::kRequest, 0x1234, 0x0022);
    message.Add<uint8_t>(0x01, 7).Add<uint32_t>(0x10, 0xdeadbeef);
    const auto data = message.Serialize();
    EXPECT_EQ(data, (std::vector<uint8_t>{0, 0x34, 0x12, 0x22, 0, 11, 0, 1, 1, 0, 7, 0x10, 4, 0,
                                          0xef, 0xbe, 0xad, 0xde}));
    const auto parsed = QmiMessage::Parse(data.data(), data.size());
    ASSERT_TRUE(parsed.has_value());
    EXPECT_EQ(parsed->id(), 0x0022);
    EXPECT_EQ(parsed->Get<uint8_t>(0x01), 7);
    EXPECT_EQ(parsed->Get<uint32_t>(0x10), 0xdeadbeef);
    // Another size, or not there.
    EXPECT_FALSE(parsed->Get<uint16_t>(0x10).has_value());
    EXPECT_FALSE(parsed->Get<uint8_t>(0x11).has_value());
}

TEST(QmiMessageTest, RejectsTruncated) {
    const auto data =
            QmiMessage(QmiMessage::Type::kIndication, 0, 1).Add<uint32_t>(0x10, 1).Serialize();
    for (size_t size = 0; size < data.size(); ++size) {
        EXPECT_FALSE(QmiMessage::Parse(data.data(), size).has_value()) << size;
    }
    // An element longer than the message.
    auto broken = data;
    broken[8] = 5;
    EXPECT_FALSE(QmiMessage::Parse(broken.data(), broken.size()).has_value());
}

TEST(LocReportsTest, Position) {
    QmiMessage report(QmiMessage::Type::kIndication, 0, 0x24);
    report.Add<uint32_t>(0x01, 0)
            .Add<double>(0x10, 12.5)
            .Add<double>(0x11, -34.25)
            .Add<float>(0x12, 10)
            .Add<uint8_t>(0x16, 68)
            .Add<float>(0x1a, 100)
            .Add<uint64_t>(0x25, 1'700'000'000'000);
    const auto location = ParsePosition(report);
    ASSERT_TRUE(location.has_value());
    EXPECT_EQ(location->gnssLocationFlags, GnssLocation::HAS_LAT_LONG |
                                                   GnssLocation::HAS_HORIZONTAL_ACCURACY |
                                                   GnssLocation::HAS_ALTITUDE);
    EXPECT_EQ(location->latitudeDegrees, 12.5);
    EXPECT_EQ(location->longitudeDegrees, -34.25);
    EXPECT_NEAR(location->horizontalAccuracyMeters, 10, 1e-6);
    EXPECT_EQ(location->altitudeMeters, 100);
    EXPECT_EQ(location->timestampMillis, 1'700'000'000'000);
}

TEST(LocReportsTest, NoFix) {
    // Still in progress, and one without a position.
    EXPECT_FALSE(ParsePosition(QmiMessage(QmiMessage::Type::kIndication, 0, 0x24)
                                       .Add<uint32_t>(0x01, 1)
                                       .Add<double>(0x10, 1)
                                       .Add<double>(0x11, 1))
                         .has_value());
    EXPECT_FALSE(ParsePosition(
                         QmiMessage(QmiMessage::Type::kIndication, 0, 0x24).Add<uint32_t>(0x01, 0))
                         .has_value());
}

TEST(LocReportsTest, SatellitesUsed) {
    EXPECT_EQ(ParseSatellitesUsed(Indication({0x2c, 5, 0, 2, 5, 0, 66, 0})),
              (std::set<uint16_t>{5, 66}));
    // The count is larger than the list.
    EXPECT_EQ(ParseSatellitesUsed(Indication({0x2c, 3, 0, 9, 5, 0})), (std::set<uint16_t>{5}));
}

TEST(LocReportsTest, Satellites) {
    std::vector<uint8_t> list = {4};
    AppendSatellite(&list, 0xff, 1, 5);
    AppendSatellite(&list, 0x03, 5, 66);
    // GLONASS without a known number, and an unknown system.
    AppendSatellite(&list, 0xff, 5, 255);
    AppendSatellite(&list, 0xff, 9, 1);
    std::vector<uint8_t> elements = {0x10};
    Append<uint16_t>(&elements, list.size());
    elements.insert(elements.end(), list.begin(), list.end());

    const auto satellites = ParseSatellites(Indication(elements), {5});
    ASSERT_EQ(satellites.size(), 2u);
    EXPECT_EQ(satellites[0].svid, 5);
    EXPECT_EQ(satellites[0].constellation, GnssConstellationType::GPS);
    EXPECT_EQ(satellites[0].cN0Dbhz, 33);
    EXPECT_EQ(satellites[0].elevationDegrees, 45);
    EXPECT_EQ(satellites[0].azimuthDegrees, 180);
    EXPECT_EQ(satellites[0].svFlag, static_cast<int>(GnssSvFlags::HAS_EPHEMERIS_DATA) |
                                            static_cast<int>(GnssSvFlags::HAS_ALMANAC_DATA) |
                                            static_cast<int>(GnssSvFlags::USED_IN_FIX));
    EXPECT_EQ(satellites[1].svid, 2);
    EXPECT_EQ(satellites[1].constellation, GnssConstellationType::GLONASS);
    EXPECT_EQ(satellites[1].cN0Dbhz, 0);
    EXPECT_EQ(satellites[1].svFlag, static_cast<int>(GnssSvFlags::NONE));
}

}  // namespace aidl::android::hardware::gnss

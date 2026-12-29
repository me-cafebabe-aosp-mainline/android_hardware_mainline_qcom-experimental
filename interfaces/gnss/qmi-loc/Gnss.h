//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

#pragma once

#include <memory>
#include <mutex>
#include <optional>
#include <set>

#include <aidl/android/hardware/gnss/BnGnss.h>
#include <android/binder_auto_utils.h>

#include "QmiMessage.h"

namespace aidl::android::hardware::gnss {

// IGnss on top of the location service (LOC) of Qualcomm modems, over QRTR.
//
// One thread (Run()) receives everything the modem sends. Requests are sent
// from binder threads as well; their responses are only checked for errors.
class Gnss : public BnGnss {
  public:
    Gnss();

    // Receives forever.
    [[noreturn]] void Run();

    ::ndk::ScopedAStatus setCallback(const std::shared_ptr<IGnssCallback>& callback) override;
    ::ndk::ScopedAStatus close() override;
    ::ndk::ScopedAStatus start() override;
    ::ndk::ScopedAStatus stop() override;
    ::ndk::ScopedAStatus startSvStatus() override;
    ::ndk::ScopedAStatus stopSvStatus() override;
    ::ndk::ScopedAStatus startNmea() override;
    ::ndk::ScopedAStatus stopNmea() override;
    ::ndk::ScopedAStatus injectTime(int64_t time_ms, int64_t time_reference_ms,
                                    int32_t uncertainty_ms) override;
    ::ndk::ScopedAStatus injectLocation(const GnssLocation& location) override;
    ::ndk::ScopedAStatus injectBestLocation(const GnssLocation& location) override;
    ::ndk::ScopedAStatus deleteAidingData(GnssAidingData flags) override;
    ::ndk::ScopedAStatus setPositionMode(const PositionModeOptions& options) override;

    // Not available.
    ::ndk::ScopedAStatus getExtensionPsds(std::shared_ptr<IGnssPsds>* out) override;
    ::ndk::ScopedAStatus getExtensionGnssConfiguration(
            std::shared_ptr<IGnssConfiguration>* out) override;
    ::ndk::ScopedAStatus getExtensionGnssMeasurement(
            std::shared_ptr<IGnssMeasurementInterface>* out) override;
    ::ndk::ScopedAStatus getExtensionGnssPowerIndication(
            std::shared_ptr<IGnssPowerIndication>* out) override;
    ::ndk::ScopedAStatus getExtensionGnssBatching(std::shared_ptr<IGnssBatching>* out) override;
    ::ndk::ScopedAStatus getExtensionGnssGeofence(std::shared_ptr<IGnssGeofence>* out) override;
    ::ndk::ScopedAStatus getExtensionGnssNavigationMessage(
            std::shared_ptr<IGnssNavigationMessageInterface>* out) override;
    ::ndk::ScopedAStatus getExtensionAGnss(std::shared_ptr<IAGnss>* out) override;
    ::ndk::ScopedAStatus getExtensionAGnssRil(std::shared_ptr<IAGnssRil>* out) override;
    ::ndk::ScopedAStatus getExtensionGnssDebug(std::shared_ptr<IGnssDebug>* out) override;
    ::ndk::ScopedAStatus getExtensionGnssVisibilityControl(
            std::shared_ptr<visibility_control::IGnssVisibilityControl>* out) override;
    ::ndk::ScopedAStatus getExtensionGnssAntennaInfo(
            std::shared_ptr<IGnssAntennaInfo>* out) override;
    ::ndk::ScopedAStatus getExtensionMeasurementCorrections(
            std::shared_ptr<measurement_corrections::IMeasurementCorrectionsInterface>* out)
            override;

  private:
    // Address of the location service.
    struct Server {
        uint32_t node = 0;
        uint32_t port = 0;
    };

    void Open();
    // Handles one packet of the socket.
    void Receive();
    void OnServer(const Server& server);
    void OnIndication(const QmiMessage& message);

    QmiMessage Request(uint16_t id);
    // False without a modem.
    bool SendLocked(const QmiMessage& message);
    bool StartSessionLocked();
    void StopSessionLocked();
    ::ndk::ScopedAStatus InjectPosition(const GnssLocation& location);
    std::shared_ptr<IGnssCallback> callback();

    std::mutex lock_;
    int socket_ = -1;
    std::optional<Server> server_;
    uint16_t transaction_ = 0;
    std::shared_ptr<IGnssCallback> callback_;
    // Whether the framework wants positions. The session is started again
    // when the modem restarts.
    bool started_ = false;
    bool satellites_wanted_ = false;
    bool nmea_wanted_ = false;
    bool single_ = false;
    uint32_t interval_ms_ = 1000;

    // Only used by Run(): satellites of the last fix.
    std::set<uint16_t> used_;

    ::ndk::ScopedAIBinder_DeathRecipient death_recipient_;
};

}  // namespace aidl::android::hardware::gnss

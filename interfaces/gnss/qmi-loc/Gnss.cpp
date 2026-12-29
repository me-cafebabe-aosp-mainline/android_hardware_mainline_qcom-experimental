//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

#define LOG_TAG "GnssQmiLoc"

#include "Gnss.h"

#include <aidl/android/hardware/gnss/BnGnssConfiguration.h>

#include <algorithm>
#include <chrono>
#include <cerrno>
#include <cstdint>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include <android-base/logging.h>
#include <linux/qrtr.h>
#include <utils/SystemClock.h>

extern "C" {
#include <libqrtr.h>
}

#include "LocReports.h"

namespace aidl::android::hardware::gnss {

namespace {

using ::ndk::ScopedAStatus;
using GnssStatusValue = IGnssCallback::GnssStatusValue;

constexpr uint32_t kLocService = 16;
constexpr size_t kMaxPacketSize = 16384;
constexpr std::chrono::seconds kRetryDelay{1};

// Messages of the location service.
constexpr uint16_t kRegisterEvents = 0x0021;
constexpr uint16_t kStart = 0x0022;
constexpr uint16_t kStop = 0x0023;
constexpr uint16_t kPositionReport = 0x0024;
constexpr uint16_t kSatelliteReport = 0x0025;
constexpr uint16_t kNmea = 0x0026;
constexpr uint16_t kTimeRequest = 0x0028;
constexpr uint16_t kPositionRequest = 0x002a;
constexpr uint16_t kEngineState = 0x002b;
constexpr uint16_t kInjectTime = 0x0038;
constexpr uint16_t kInjectPosition = 0x0039;
constexpr uint16_t kSetNmeaTypes = 0x003e;
constexpr uint16_t kDeleteAssistanceData = 0x0044;
constexpr uint16_t kSetOperationMode = 0x004a;

// Position, satellites, NMEA, time and position requests, engine state.
constexpr uint64_t kEvents = 1 << 0 | 1 << 1 | 1 << 2 | 1 << 4 | 1 << 6 | 1 << 7;
// GGA, RMC, GSV, GSA, VTG, GLGSV, GNGSA.
constexpr uint32_t kNmeaTypes = 0x19f;
constexpr uint32_t kStandalone = 4;
constexpr uint8_t kSessionId = 1;
constexpr uint32_t kPeriodicFixes = 1;
constexpr uint32_t kSingleFix = 2;
constexpr uint32_t kNoIntermediateReports = 2;
constexpr uint32_t kEngineOn = 1;

ScopedAStatus Unsupported() {
    return ScopedAStatus::fromExceptionCode(EX_UNSUPPORTED_OPERATION);
}

// There is nothing to configure, but the framework needs the interface: it uses
// its version without a null check when the modem asks for a position.
class GnssConfiguration : public BnGnssConfiguration {
  public:
    ScopedAStatus setSuplVersion(int32_t) override { return Unsupported(); }
    ScopedAStatus setSuplMode(int32_t) override { return Unsupported(); }
    ScopedAStatus setLppProfile(int32_t) override { return Unsupported(); }
    ScopedAStatus setGlonassPositioningProtocol(int32_t) override { return Unsupported(); }
    ScopedAStatus setEmergencySuplPdn(bool) override { return Unsupported(); }
    ScopedAStatus setEsExtensionSec(int32_t) override { return Unsupported(); }
    ScopedAStatus setBlocklist(const std::vector<BlocklistedSource>&) override {
        return Unsupported();
    }
};

ScopedAStatus Failed() {
    return ScopedAStatus::fromServiceSpecificError(IGnss::ERROR_GENERIC);
}

}  // namespace

Gnss::Gnss()
    : death_recipient_(AIBinder_DeathRecipient_new([](void* cookie) {
          LOG(WARNING) << "the framework died";
          static_cast<Gnss*>(cookie)->close();
      })) {}

void Gnss::Run() {
    while (true) {
        if (socket_ < 0) Open();
        if (socket_ < 0 || qrtr_poll(socket_, -1) < 0) {
            std::this_thread::sleep_for(kRetryDelay);
            continue;
        }
        Receive();
    }
}

void Gnss::Open() {
    const int fd = qrtr_open(0);
    if (fd < 0) return;
    if (qrtr_new_lookup(fd, kLocService, 0, 0) < 0) {
        PLOG(ERROR) << "cannot look up the location service";
        qrtr_close(fd);
        return;
    }
    std::lock_guard<std::mutex> lock(lock_);
    socket_ = fd;
}

void Gnss::Receive() {
    std::vector<uint8_t> buffer(kMaxPacketSize);
    sockaddr_qrtr from = {};
    socklen_t from_size = sizeof(from);
    const ssize_t size = recvfrom(socket_, buffer.data(), buffer.size(), 0,
                                  reinterpret_cast<sockaddr*>(&from), &from_size);
    if (size < 0) {
        if (errno == EINTR || errno == EAGAIN) return;
        // ENETRESET when the modem restarts.
        PLOG(WARNING) << "receiving failed, starting over";
        std::lock_guard<std::mutex> lock(lock_);
        qrtr_close(socket_);
        socket_ = -1;
        server_.reset();
        return;
    }

    qrtr_packet packet = {};
    if (qrtr_decode(&packet, buffer.data(), size, &from) < 0) return;
    switch (packet.type) {
        case QRTR_TYPE_NEW_SERVER:
            // An empty one ends the list of servers.
            if (packet.service == kLocService && packet.port != 0) {
                OnServer({packet.node, packet.port});
            }
            break;
        case QRTR_TYPE_DEL_SERVER: {
            std::lock_guard<std::mutex> lock(lock_);
            if (server_.has_value() && server_->node == packet.node &&
                server_->port == packet.port) {
                LOG(WARNING) << "the location service is gone";
                server_.reset();
            }
            break;
        }
        case QRTR_TYPE_DATA: {
            const auto message = QmiMessage::Parse(static_cast<const uint8_t*>(packet.data),
                                                   packet.data_len);
            if (!message.has_value()) break;
            if (message->type() == QmiMessage::Type::kIndication) {
                OnIndication(*message);
            } else if (const auto result = message->Bytes(0x02);
                       result.has_value() && result->size() == 4 && (*result)[0] != 0) {
                LOG(WARNING) << "request " << message->id() << " failed: error "
                             << QmiMessage::Load<uint16_t>(result->data() + 2);
            }
            break;
        }
        default:
            break;
    }
}

void Gnss::OnServer(const Server& server) {
    std::lock_guard<std::mutex> lock(lock_);
    LOG(INFO) << "location service at " << server.node << ":" << server.port;
    server_ = server;
    SendLocked(Request(kRegisterEvents).Add<uint64_t>(0x01, kEvents));
    SendLocked(Request(kSetOperationMode).Add<uint32_t>(0x01, kStandalone));
    SendLocked(Request(kSetNmeaTypes).Add<uint32_t>(0x01, kNmeaTypes));
    if (started_) StartSessionLocked();
}

void Gnss::OnIndication(const QmiMessage& message) {
    const auto callback = this->callback();
    if (callback == nullptr) return;
    bool satellites_wanted;
    bool nmea_wanted;
    {
        std::lock_guard<std::mutex> lock(lock_);
        // Reports of the session before, still on their way.
        if (!started_ && message.id() != kEngineState) return;
        satellites_wanted = satellites_wanted_;
        nmea_wanted = nmea_wanted_;
    }

    switch (message.id()) {
        case kPositionReport: {
            auto location = ParsePosition(message);
            if (!location.has_value()) {
                used_.clear();
                break;
            }
            used_ = ParseSatellitesUsed(message);
            location->elapsedRealtime.flags = ElapsedRealtime::HAS_TIMESTAMP_NS;
            location->elapsedRealtime.timestampNs = ::android::elapsedRealtimeNano();
            callback->gnssLocationCb(*location);
            break;
        }
        case kSatelliteReport:
            if (satellites_wanted) callback->gnssSvStatusCb(ParseSatellites(message, used_));
            break;
        case kNmea:
            if (const auto bytes = message.Bytes(0x01); nmea_wanted && bytes.has_value()) {
                const auto now = std::chrono::system_clock::now().time_since_epoch();
                std::string sentence(bytes->begin(), bytes->end());
                // Without a terminator, if there is one.
                sentence.resize(std::min(sentence.size(), sentence.find('\0')));
                callback->gnssNmeaCb(
                        std::chrono::duration_cast<std::chrono::milliseconds>(now).count(),
                        sentence);
            }
            break;
        case kTimeRequest:
            callback->gnssRequestTimeCb();
            break;
        case kPositionRequest:
            callback->gnssRequestLocationCb(/*independentFromGnss=*/true,
                                            /*isUserEmergency=*/false);
            break;
        case kEngineState:
            callback->gnssStatusCb(message.Get<uint32_t>(0x01) == kEngineOn
                                           ? GnssStatusValue::ENGINE_ON
                                           : GnssStatusValue::ENGINE_OFF);
            break;
        default:
            break;
    }
}

QmiMessage Gnss::Request(uint16_t id) {
    return QmiMessage(QmiMessage::Type::kRequest, ++transaction_, id);
}

bool Gnss::SendLocked(const QmiMessage& message) {
    if (!server_.has_value() || socket_ < 0) return false;
    const auto data = message.Serialize();
    if (qrtr_sendto(socket_, server_->node, server_->port, data.data(), data.size()) < 0) {
        PLOG(ERROR) << "cannot send request " << message.id();
        return false;
    }
    return true;
}

bool Gnss::StartSessionLocked() {
    return SendLocked(Request(kStart)
                              .Add<uint8_t>(0x01, kSessionId)
                              .Add<uint32_t>(0x10, single_ ? kSingleFix : kPeriodicFixes)
                              .Add<uint32_t>(0x12, kNoIntermediateReports)
                              .Add<uint32_t>(0x13, interval_ms_));
}

void Gnss::StopSessionLocked() {
    SendLocked(Request(kStop).Add<uint8_t>(0x01, kSessionId));
}

std::shared_ptr<IGnssCallback> Gnss::callback() {
    std::lock_guard<std::mutex> lock(lock_);
    return callback_;
}

ScopedAStatus Gnss::setCallback(const std::shared_ptr<IGnssCallback>& callback) {
    if (callback == nullptr) {
        return ScopedAStatus::fromServiceSpecificError(ERROR_INVALID_ARGUMENT);
    }
    {
        std::lock_guard<std::mutex> lock(lock_);
        callback_ = callback;
    }
    AIBinder_linkToDeath(callback->asBinder().get(), death_recipient_.get(), this);

    callback->gnssSetCapabilitiesCb(IGnssCallback::CAPABILITY_SCHEDULING |
                                    IGnssCallback::CAPABILITY_SINGLE_SHOT |
                                    IGnssCallback::CAPABILITY_ON_DEMAND_TIME);
    IGnssCallback::GnssSystemInfo info;
    // No raw measurements, which Android expects of anything newer.
    info.yearOfHw = 2015;
    info.name = "Qualcomm modem, QMI location service";
    callback->gnssSetSystemInfoCb(info);
    return ScopedAStatus::ok();
}

ScopedAStatus Gnss::close() {
    stop();
    std::lock_guard<std::mutex> lock(lock_);
    callback_.reset();
    satellites_wanted_ = nmea_wanted_ = false;
    return ScopedAStatus::ok();
}

ScopedAStatus Gnss::start() {
    std::shared_ptr<IGnssCallback> callback;
    {
        std::lock_guard<std::mutex> lock(lock_);
        // Without a modem the session starts when there is one.
        started_ = true;
        if (server_.has_value() && !StartSessionLocked()) {
            started_ = false;
            return Failed();
        }
        callback = callback_;
    }
    if (callback != nullptr) callback->gnssStatusCb(GnssStatusValue::SESSION_BEGIN);
    return ScopedAStatus::ok();
}

ScopedAStatus Gnss::stop() {
    std::shared_ptr<IGnssCallback> callback;
    {
        std::lock_guard<std::mutex> lock(lock_);
        if (!started_) return ScopedAStatus::ok();
        started_ = false;
        StopSessionLocked();
        callback = callback_;
    }
    if (callback != nullptr) callback->gnssStatusCb(GnssStatusValue::SESSION_END);
    return ScopedAStatus::ok();
}

ScopedAStatus Gnss::startSvStatus() {
    std::lock_guard<std::mutex> lock(lock_);
    satellites_wanted_ = true;
    return ScopedAStatus::ok();
}

ScopedAStatus Gnss::stopSvStatus() {
    std::lock_guard<std::mutex> lock(lock_);
    satellites_wanted_ = false;
    return ScopedAStatus::ok();
}

ScopedAStatus Gnss::startNmea() {
    std::lock_guard<std::mutex> lock(lock_);
    nmea_wanted_ = true;
    return ScopedAStatus::ok();
}

ScopedAStatus Gnss::stopNmea() {
    std::lock_guard<std::mutex> lock(lock_);
    nmea_wanted_ = false;
    return ScopedAStatus::ok();
}

ScopedAStatus Gnss::injectTime(int64_t time_ms, int64_t time_reference_ms,
                               int32_t uncertainty_ms) {
    const int64_t now_ms = time_ms + ::android::elapsedRealtime() - time_reference_ms;
    std::lock_guard<std::mutex> lock(lock_);
    const bool sent = SendLocked(Request(kInjectTime)
                                         .Add<uint64_t>(0x01, now_ms)
                                         .Add<uint32_t>(0x02, std::max(uncertainty_ms, 1)));
    return sent ? ScopedAStatus::ok() : Failed();
}

ScopedAStatus Gnss::InjectPosition(const GnssLocation& location) {
    constexpr int kNeeded = GnssLocation::HAS_LAT_LONG | GnssLocation::HAS_HORIZONTAL_ACCURACY;
    if ((location.gnssLocationFlags & kNeeded) != kNeeded) {
        return ScopedAStatus::fromServiceSpecificError(ERROR_INVALID_ARGUMENT);
    }
    std::lock_guard<std::mutex> lock(lock_);
    auto request = Request(kInjectPosition);
    request.Add<double>(0x10, location.latitudeDegrees)
            .Add<double>(0x11, location.longitudeDegrees)
            .Add<float>(0x12, location.horizontalAccuracyMeters)
            .Add<uint8_t>(0x13, 68);
    if (location.elapsedRealtime.flags & ElapsedRealtime::HAS_TIMESTAMP_NS) {
        const int64_t age_ns =
                ::android::elapsedRealtimeNano() - location.elapsedRealtime.timestampNs;
        request.Add<uint32_t>(0x1c, std::clamp<int64_t>(age_ns / 1'000'000, 0, UINT32_MAX));
    }
    return SendLocked(request) ? ScopedAStatus::ok() : Failed();
}

ScopedAStatus Gnss::injectLocation(const GnssLocation& location) {
    return InjectPosition(location);
}

ScopedAStatus Gnss::injectBestLocation(const GnssLocation& location) {
    return InjectPosition(location);
}

ScopedAStatus Gnss::deleteAidingData(GnssAidingData flags) {
    if (flags != GnssAidingData::ALL) return Unsupported();
    std::lock_guard<std::mutex> lock(lock_);
    return SendLocked(Request(kDeleteAssistanceData).Add<uint8_t>(0x01, 1)) ? ScopedAStatus::ok()
                                                                            : Failed();
}

ScopedAStatus Gnss::setPositionMode(const PositionModeOptions& options) {
    std::lock_guard<std::mutex> lock(lock_);
    single_ = options.recurrence == GnssPositionRecurrence::RECURRENCE_SINGLE;
    // The modem reports once per second at most.
    interval_ms_ = std::max(options.minIntervalMs, 1000);
    if (started_ && server_.has_value()) {
        StopSessionLocked();
        if (!StartSessionLocked()) return Failed();
    }
    return ScopedAStatus::ok();
}

// The framework uses the result of these without a null check when the call
// succeeds, so an extension that is missing has to be reported as an error.
ScopedAStatus Gnss::getExtensionPsds(std::shared_ptr<IGnssPsds>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionGnssBatching(std::shared_ptr<IGnssBatching>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionGnssGeofence(std::shared_ptr<IGnssGeofence>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionGnssNavigationMessage(
        std::shared_ptr<IGnssNavigationMessageInterface>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionMeasurementCorrections(
        std::shared_ptr<measurement_corrections::IMeasurementCorrectionsInterface>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionGnssConfiguration(std::shared_ptr<IGnssConfiguration>* out) {
    *out = ndk::SharedRefBase::make<GnssConfiguration>();
    return ScopedAStatus::ok();
}

ScopedAStatus Gnss::getExtensionGnssMeasurement(std::shared_ptr<IGnssMeasurementInterface>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionGnssPowerIndication(std::shared_ptr<IGnssPowerIndication>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionAGnss(std::shared_ptr<IAGnss>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionAGnssRil(std::shared_ptr<IAGnssRil>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionGnssDebug(std::shared_ptr<IGnssDebug>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionGnssVisibilityControl(
        std::shared_ptr<visibility_control::IGnssVisibilityControl>*) {
    return Unsupported();
}

ScopedAStatus Gnss::getExtensionGnssAntennaInfo(std::shared_ptr<IGnssAntennaInfo>*) {
    return Unsupported();
}

}  // namespace aidl::android::hardware::gnss

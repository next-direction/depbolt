#include <catch2/catch_test_macros.hpp>
#include <fmt/format.h>
#include <nlohmann/json.hpp>
#include <spdlog/spdlog.h>
#include <yaml-cpp/yaml.h>

static_assert(JSON_DIAGNOSTICS == 1);

TEST_CASE("configured libraries work together") {
    const auto value = YAML::Load("answer: 42")["answer"].as<int>();
    const nlohmann::json result = {{"value", value}};
    spdlog::info("{}", result.dump());
    REQUIRE(fmt::format("{}", value) == "42");
}

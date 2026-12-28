// Runs cases.txt with the CUBRID JDBC driver and prints each result in the form that
// examples/jdbc_compare.rs prints for this driver. See scripts/jdbc_compare.sh.
//
//   java -cp cubrid_jdbc.jar JdbcCompare.java <jdbc url> <user> <cases file>

import java.io.PrintStream;
import java.math.BigDecimal;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.sql.Connection;
import java.sql.DriverManager;
import java.sql.ResultSet;
import java.sql.ResultSetMetaData;
import java.sql.SQLException;
import java.sql.Statement;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;

public class JdbcCompare {
    /** JDBC names of types that this driver, like the server, names differently. */
    private static final Map<String, String> TYPE_NAMES =
            Map.of(
                    "DECIMAL", "NUMERIC",
                    "INT", "INTEGER",
                    "BIT VARYING", "VARBIT",
                    "NCHAR VARYING", "VARNCHAR",
                    "", "NULL");

    public static void main(String[] args) throws Exception {
        PrintStream out = new PrintStream(System.out, true, "UTF-8");
        Class.forName("cubrid.jdbc.driver.CUBRIDDriver");
        try (Connection connection = DriverManager.getConnection(args[0], args[1], "")) {
            // A LOB of a select list exists only until the end of the transaction.
            connection.setAutoCommit(false);
            System.err.println("JDBC driver: " + connection.getMetaData().getDriverVersion());
            for (String line : Files.readAllLines(Paths.get(args[2]), StandardCharsets.UTF_8)) {
                if (line.isBlank() || line.startsWith("#")) continue;
                String[] parts = line.split(": ", 2);
                boolean setup = parts[0].equals("setup");
                String result;
                try (Statement statement = connection.createStatement()) {
                    result = run(statement, parts[1]);
                } catch (SQLException e) {
                    if (setup) throw e;
                    result = "error " + e.getErrorCode();
                }
                connection.commit();
                if (!setup) out.println(parts[0] + ": " + result);
            }
        }
    }

    private static String run(Statement statement, String sql) throws SQLException {
        if (!statement.execute(sql)) return "affected " + statement.getUpdateCount();
        List<String> rows = new ArrayList<>();
        try (ResultSet rs = statement.getResultSet()) {
            ResultSetMetaData meta = rs.getMetaData();
            List<String> types = new ArrayList<>();
            for (int i = 1; i <= meta.getColumnCount(); i++) types.add(type(meta, i));
            rows.add(String.join(", ", types));
            while (rs.next()) {
                List<String> row = new ArrayList<>();
                for (int i = 1; i <= meta.getColumnCount(); i++) {
                    row.add(column(rs, i, types.get(i - 1)));
                }
                rows.add(String.join(", ", row));
            }
        }
        return String.join(" | ", rows);
    }

    private static String type(ResultSetMetaData meta, int column) throws SQLException {
        String name = meta.getColumnTypeName(column);
        name = TYPE_NAMES.getOrDefault(name, name);
        if (name.equals("NUMERIC")) {
            name += "(" + meta.getPrecision(column) + "," + meta.getScale(column) + ")";
        }
        return name;
    }

    private static String column(ResultSet rs, int column, String type) throws SQLException {
        // getObject returns a Boolean for BIT(8).
        Object value = type.contains("BIT") ? rs.getBytes(column) : rs.getObject(column);
        if (type.equals("SET") || type.equals("MULTISET")) {
            // The order of the elements has no meaning.
            if (value == null) return "NULL";
            List<String> elements = elements((Object[]) value);
            Collections.sort(elements);
            return "{" + String.join(", ", elements) + "}";
        }
        try {
            return text(value);
        } catch (SQLException | RuntimeException e) {
            return "unreadable: " + e;
        }
    }

    private static List<String> elements(Object[] values) throws SQLException {
        List<String> result = new ArrayList<>();
        for (Object value : values) result.add(text(value));
        return result;
    }

    private static String text(Object value) throws SQLException {
        if (value == null) return "NULL";
        if (value instanceof Short || value instanceof Integer || value instanceof Long) {
            return value.toString();
        }
        if (value instanceof BigDecimal) return ((BigDecimal) value).toPlainString();
        if (value instanceof Float) {
            return String.format("bits %08x", Float.floatToRawIntBits((Float) value));
        }
        if (value instanceof Double) {
            return String.format("bits %016x", Double.doubleToRawLongBits((Double) value));
        }
        if (value instanceof String) return quoted((String) value);
        if (value instanceof byte[]) {
            StringBuilder hex = new StringBuilder("x");
            for (byte b : (byte[]) value) hex.append(String.format("%02x", b));
            return hex.toString();
        }
        if (value instanceof cubrid.sql.CUBRIDTimestamptz) {
            cubrid.sql.CUBRIDTimestamptz zoned = (cubrid.sql.CUBRIDTimestamptz) value;
            return time("yyyy-MM-dd HH:mm:ss.SSS", zoned) + " " + zoned.getTimezone();
        }
        if (value instanceof java.sql.Timestamp) return time("yyyy-MM-dd HH:mm:ss.SSS", value);
        if (value instanceof java.sql.Time) return time("HH:mm:ss", value);
        if (value instanceof java.sql.Date) return time("yyyy-MM-dd", value);
        if (value instanceof java.sql.Blob) return "LOB of " + ((java.sql.Blob) value).length();
        if (value instanceof java.sql.Clob) return "LOB of " + ((java.sql.Clob) value).length();
        if (value instanceof Object[]) {
            return "{" + String.join(", ", elements((Object[]) value)) + "}";
        }
        return "unknown " + value.getClass().getName();
    }

    private static String time(String pattern, Object value) {
        return new SimpleDateFormat(pattern).format(value);
    }

    private static String quoted(String text) {
        StringBuilder result = new StringBuilder("'");
        for (char c : text.toCharArray()) {
            if (c < ' ') result.append(String.format("\\x%02x", (int) c));
            else result.append(c);
        }
        return result.append("'").toString();
    }
}
